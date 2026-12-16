//! `/cli/mail/messages|read|attachments|wait` — READ-concern handlers
//! (mail slice S4: the RFC 8621 read proxy + the long-poll `wait`
//! verification-code primitive).
//!
//! Dispatched by the `crate::mail_routes` shim (GETs, `token_ok`); the
//! dispatcher runs these four paths in `spawn_blocking` because they
//! dial Stalwart over blocking reqwest and `wait` holds the request
//! open for up to 900 s. AUTH/GATING contract (PRD §8.1): reads are
//! always allowed for the OWNING workspace — the caller's `project`
//! resolves server-side to `owner_project_id` (never trusted from
//! params) and every explicitly named address/message passes
//! [`messages::owned_active_address`], whose failure is S3's MASKED
//! `not_found` (a workspace never learns what exists outside it).
//!
//! §17.5 seam: each address resolves its backend through
//! [`messages::backend_for_address`] — local Stalwart via
//! `domains::engine_from_db` (503 `not_ready` when the server isn't
//! up), or (S9) the user's OWN external IMAP inbox via
//! [`external::ExternalImapBackend`] when the address has a
//! `mail_external_inboxes` row bound to the calling workspace.
//! Ownership masking, §8.1 markers, and never-log-bodies apply
//! IDENTICALLY to both — external content flows through the same
//! handlers below, no duplication. No handler talks to a protocol
//! client directly.
//!
//! UNTRUSTED-CONTENT contract (§8.1): bodies come back wrapped in the
//! exact BEGIN/END EXTERNAL EMAIL markers (applied in
//! [`messages::shape_full_json`], NOT in the JMAP client). Attachments
//! are never auto-opened — `attachments --get` writes bytes to a path
//! resolved INSIDE the calling workspace ([`messages::
//! resolve_out_path`], §10) and nothing more. Bodies are never logged
//! (pre-mortem #16).
//!
//! `wait` (§8.2 BINDING): filters to/from/subject, timeout default
//! 300 s / max 900 s, match-from = call time − 60 s grace, poll every
//! 2 s inside the held request; match → the FULL message in `read`
//! format, marked read; timeout → `{ok:true, timedOut:true}` 200 (the
//! CLI maps it to exit 2). Per-workspace concurrent-wait cap wired
//! from day one (pre-mortem #10).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;

use crate::cli_response::CliResponse;
use crate::mail::messages::{
    self, ListError, MailBackend, MailFolder, ManageBackend, ReadBackend, ReadError, WatchAddress,
};
use crate::mail::{access, domains, external, external_imap, graph, raw_read};
use k2_core::brand::CLI_NAME;
use k2_core::cli_name;

// ── Response helpers (the S2/S3 error contract) ─────────────────────────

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

/// A failed attachment fetch (list or download), saying whether to retry
/// (0.46.17): `retry` = `safe` (a passing failure: the fetch only reads,
/// and --out is written only once the whole attachment has arrived, so
/// nothing was written), `after_relink` (the provider refused the
/// credential: retrying won't help until a person links the inbox again).
/// K2's own busy / cool-down answers keep their `retry_after_s`.
fn attachment_fetch_error(hint: String) -> CliResponse {
    if crate::mail::imap_guard::parse_tag(&hint).is_some() {
        return read_error_response(ReadError::Engine(hint));
    }
    let (retry, tail) = if crate::mail::relink::is_credential_refused(&hint) {
        (
            "after_relink",
            concat!(
                "Retrying won't help: a person links this inbox again ('",
                k2_core::cli_name!(),
                " mail link relink <address>'). Nothing was written."
            ),
        )
    } else {
        (
            "safe",
            "Safe to retry (once, not in a loop): nothing was written, and a retry fetches the \
             same attachment again.",
        )
    };
    let mut resp = error_response("502 Bad Gateway", "engine", &format!("{hint} — {tail}"));
    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
        v["error"]["retry"] = serde_json::json!(retry);
        resp.body = v.to_string();
    }
    resp
}

fn read_error_response(err: ReadError) -> CliResponse {
    match err {
        ReadError::Usage(hint) => error_response("400 Bad Request", "usage", &hint),
        ReadError::NotFound(hint) => error_response("404 Not Found", "not_found", &hint),
        ReadError::Engine(hint) => error_response("502 Bad Gateway", "engine", &hint),
    }
}

/// Map a list failure onto the wire contract: an engine/transport fault
/// is a 502 `engine`; a mistyped `--folder`/`--junk` OR a linked-IMAP
/// search-window/SEARCH-cap failure is a 400 `usage`. Both backends
/// classify identically (§17.5 uniform seam).
pub(crate) fn list_error_response(err: ListError) -> CliResponse {
    match err {
        ListError::Engine(hint) => error_response("502 Bad Gateway", "engine", &hint),
        ListError::Usage(hint) => error_response("400 Bad Request", "usage", &hint),
        ListError::NotFound(hint) => error_response("404 Not Found", "not_found", &hint),
        ListError::UnknownFolder { requested, available } => {
            // A mailbox can have hundreds of folders: the first 50, then a
            // count (`folder list` has them all).
            let list = if available.is_empty() {
                "(none visible)".to_string()
            } else if available.len() > 50 {
                format!("{} … (+{} more; {} mail folder list has them all)", available[..50].join(", "), available.len() - 50, CLI_NAME)
            } else {
                available.join(", ")
            };
            error_response(
                "400 Bad Request",
                "usage",
                &format!("no folder '{requested}' here — available: {list}"),
            )
        }
    }
}

/// #31.4: fold a per-inbox failure into a compact `{address, code,
/// hint}` entry for the all-inbox sweep. `code`/`hint` are lifted from
/// the SAME error body a single-address call would return, so nothing
/// new is exposed — and every address that reaches this loop is one the
/// caller can already read, so naming it leaks no existence (masking is
/// enforced upstream in `watch_list`, never here).
fn inbox_error_json(address: &str, resp: &CliResponse) -> serde_json::Value {
    let parsed: serde_json::Value = serde_json::from_str(&resp.body).unwrap_or_default();
    let code = parsed["error"]["code"].as_str().unwrap_or("engine");
    let hint = parsed["error"]["hint"].as_str().unwrap_or("");
    serde_json::json!({ "address": address, "code": code, "hint": hint })
}

/// Read-page defaults: a sane default page and a hard per-page ceiling
/// (an agent walks beyond it with the `offset` cursor, never a giant
/// single fetch).
const DEFAULT_PAGE: usize = 25;
const MAX_PAGE: usize = 200;

fn ok_json(v: serde_json::Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

/// Resolve the caller's workspace to `(path, project_id)` — the
/// server-side identity step every workspace-scoped route uses
/// (mirrors routes_addresses; identity from the resolved workspace,
/// never from raw params).
fn resolve_caller(project: &str) -> Result<(String, String), CliResponse> {
    // Wave 0: prefers scoped principal over client project= claim.
    crate::mail::identity::resolve_caller(project)
}

/// Resolve the app-password for a LINKED inbox from the vault, mapping
/// the two failure shapes onto detail-free 503 `not_ready`s. An
/// OAuth-IMAP row (Gmail XOAUTH2) needs no app-password here — `login()`
/// mints the access token itself and IGNORES this param — so it resolves
/// to an empty string. The vault's own `Err` text can carry a filesystem
/// path / keychain detail, so it is NEVER forwarded to the caller (M3):
/// the read-failure case reuses the same generic reconnect guidance as
/// the missing-credential case. The one seam both `backend_for` and
/// `manage_backend_for` share.
fn resolve_linked_password(
    secrets: &dyn crate::mail::secrets::SecretStore,
    row: &k2_core::db::schema::MailExternalInbox,
    address: &str,
) -> Result<String, CliResponse> {
    let is_oauth = matches!(
        external::read_oauth_fields(&row.id),
        Ok(f) if f.auth_kind == external::AUTH_OAUTH
    );
    if is_oauth {
        return Ok(String::new());
    }
    match secrets.resolve(&external::vault_key(&row.id)) {
        Ok(Some(p)) => Ok(p),
        Ok(None) => Err(error_response(
            "503 Service Unavailable",
            "not_ready",
            &format!(
                "credentials for '{address}' are missing from the vault — your \
                 human can reconnect it with '{CLI_NAME} mail link add'"
            ),
        )),
        Err(_) => Err(error_response(
            "503 Service Unavailable",
            "not_ready",
            &format!(
                "credentials for '{address}' could not be read from the vault — \
                 your human can reconnect it with '{CLI_NAME} mail link add'"
            ),
        )),
    }
}

/// Client `from` filter for messages/wait — NOT the identity stamp.
///
/// Wave 0 / dual-auth `stamp_principal` writes the agent address into
/// `from=`. Mail list/wait treat `from` as an IMAP/JMAP From: substring
/// filter. Under a scoped passport that became `FROM "<workspace-uuid>"`
/// and always returned empty while folder list (no filter) still worked
/// (#38 agent AKRI retest). Dispatcher restores client --from after stamp;
/// this belt also drops a remaining stamp when `principal_bound` is set
/// and `from` equals the stamped `project_id` (common agent_address shape).
fn mail_from_filter(params: &HashMap<String, String>) -> Option<String> {
    let from = crate::cli::opt_param(params, "from")?;
    if params.get("principal_bound").map(|s| s == "1").unwrap_or(false) {
        if let Some(pid) = params.get("project_id") {
            if from == *pid {
                return None;
            }
        }
    }
    Some(from)
}

/// §17.5: resolve one address's backend and construct it — the ONLY
/// place a backend is instantiated. `LocalStalwart` → the production
/// JMAP client from the `mail_server` row (503 `not_ready` when
/// absent/stopped); `ExternalImap` (S9) → the address's
/// `mail_external_inboxes` row + its vault credential (503 when the
/// credential is gone — re-add fixes it). Callers only ever see
/// `dyn ReadBackend`.
pub(crate) fn backend_for(address: &str) -> Result<Box<dyn ReadBackend>, CliResponse> {
    match messages::backend_for_address(address) {
        MailBackend::LocalStalwart => {
            let (client, hostname) = domains::engine_from_db().map_err(|hint| {
                error_response("503 Service Unavailable", "not_ready", &hint)
            })?;
            Ok(Box::new(messages::StalwartReadBackend::new(client, hostname)))
        }
        MailBackend::ExternalImap => {
            // A remove can race the seam answer — mask, like any
            // unknown address.
            let Some(row) = external::inbox_for_address(address) else {
                return Err(error_response(
                    "404 Not Found",
                    "not_found",
                    &format!("no address '{address}' in this workspace"),
                ));
            };
            crate::mail::capabilities::mail_scope_gate(&row, "mail.read")?;
            let secrets = crate::mail::secrets::FileSecretStore::default();
            let password = resolve_linked_password(&secrets, &row, address)?;
            Ok(Box::new(external::ExternalImapBackend::new(
                row,
                password,
                std::sync::Arc::new(external_imap::RealImapOps),
            )))
        }
        MailBackend::Graph => {
            // Microsoft Graph (O3): no vault password to resolve — the
            // Bearer token is minted per-request INSIDE RealGraphHttp via
            // the O1 engine, so the seam here only needs the row.
            let Some(row) = external::inbox_for_address(address) else {
                return Err(error_response(
                    "404 Not Found",
                    "not_found",
                    &format!("no address '{address}' in this workspace"),
                ));
            };
            crate::mail::capabilities::mail_scope_gate(&row, "mail.read")?;
            let http = std::sync::Arc::new(graph::RealGraphHttp::new(row.id.clone()));
            Ok(Box::new(graph::GraphBackend::new(row, http)))
        }
    }
}

/// The mail watcher's backend for an inbox: the one the read routes use.
pub(crate) fn watch_backend_for(address: &str) -> Option<Box<dyn ReadBackend>> {
    backend_for(address).ok()
}

/// `(address, the backend's account handle)` for an inbox.
pub(crate) fn watch_account_for(address: &str) -> Option<(String, String)> {
    match messages::backend_for_address(address) {
        MailBackend::LocalStalwart => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT stalwart_account_id FROM mail_addresses WHERE lower(address) = lower(?1) AND status = 'active'",
                rusqlite::params![address],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .map(|acct| (address.to_string(), acct))
        }
        _ => external::inbox_for_address(address).map(|row| (address.to_string(), row.id)),
    }
}

/// A linked inbox's stored password (empty for OAuth), for the watcher.
pub(crate) fn watch_password(row: &k2_core::db::schema::MailExternalInbox) -> Result<String, String> {
    let secrets = crate::mail::secrets::FileSecretStore::default();
    resolve_linked_password(&secrets, row, &row.email_address).map_err(|r| r.body)
}

/// The (address, account) watch list for a request: an explicit
/// address must pass the masked ownership gate; no address = every
/// ACTIVE address the workspace owns PLUS (S9) every external inbox
/// bound to it — external handles "just work" in messages/read/wait,
/// no new flags. Rows minted in a degraded state (no Stalwart account)
/// fail loudly when explicitly targeted and are skipped in the
/// all-addresses sweep (doc'd on `mail::addresses`).
fn watch_list(
    project_id: &str,
    explicit: Option<&str>,
) -> Result<Vec<WatchAddress>, CliResponse> {
    if let Some(addr) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        // S11: ONE read gate over hosted + linked. A workspace reads an
        // inbox when it is the PRIMARY or holds a read+ grant; anything
        // else answers the SAME masked not_found (no existence leak,
        // and the failure never reveals which world the address lives
        // in). `account_id` is the backend handle (hosted = Stalwart
        // account; linked = the external row id).
        return match crate::mail::access::can_read(project_id, addr) {
            Ok(inbox) => {
                let Some(account_id) = inbox.account_id else {
                    return Err(error_response(
                        "502 Bad Gateway",
                        "engine",
                        &format!("address '{}' has no mailbox on the mail server", inbox.address),
                    ));
                };
                Ok(vec![WatchAddress { address: inbox.address, account_id }])
            }
            Err(e @ ReadError::Usage(_)) => Err(read_error_response(e)),
            Err(e) => Err(read_error_response(e)),
        };
    }
    // No explicit address: every inbox the workspace can READ — owned OR
    // granted, across BOTH sources (S11 unified sweep).
    let mut watch: Vec<WatchAddress> = crate::mail::access::readable_hosted(project_id)
        .into_iter()
        .map(|(address, account_id)| WatchAddress { address, account_id })
        .collect();
    // MCS4: a linked inbox consented for its calendar only has no mail to
    // sweep (an explicit address still answers capability_missing).
    watch.extend(
        crate::mail::access::readable_linked(project_id)
            .into_iter()
            .filter(|(_, inbox_id)| crate::mail::capabilities::linked_row_has_mail(inbox_id))
            .map(|(address, inbox_id)| WatchAddress { address, account_id: inbox_id }),
    );
    Ok(watch)
}

/// Decode + ownership-gate an opaque message id: the address inside
/// the token must be an ACTIVE address of the CALLING workspace — or
/// (S9) an external inbox BOUND to it (the backend handle is then the
/// external row id). Every mismatch answers the same masked
/// message-level not_found.
fn owned_message(
    project_id: &str,
    token: &str,
) -> Result<(String, String, String), CliResponse> {
    let Some((address, email_id)) = messages::decode_message_id(token) else {
        return Err(error_response(
            "400 Bad Request",
            "usage",
            concat!("invalid message id — use an id from '", cli_name!(), " mail messages'"),
        ));
    };
    let masked = || {
        error_response(
            "404 Not Found",
            "not_found",
            &format!("no message '{token}' in this workspace{}", crate::mail::mailbox_guard::masked_hint()),
        )
    };
    // S11 unified read gate (hosted + linked): the address in the token
    // must be one the caller can READ. Every mismatch answers the same
    // masked message-level not_found.
    match crate::mail::access::can_read(project_id, &address) {
        Ok(inbox) => {
            let Some(account_id) = inbox.account_id else {
                return Err(masked());
            };
            Ok((inbox.address, account_id, email_id))
        }
        Err(ReadError::Usage(hint)) => Err(error_response("400 Bad Request", "usage", &hint)),
        Err(_) => Err(masked()),
    }
}

// ── GET /cli/mail/messages ──────────────────────────────────────────────

/// Which folder `k2 mail messages` reads: `--junk`, or `--folder <name>`
/// (never both: usage); else a search (`--query`) looks in every folder
/// (0.47.6: mail a rule moved out of the Inbox is found, and each result
/// names its folder); else the Inbox. `wait` never comes here: it stays
/// on the Inbox.
pub(crate) fn messages_folder(
    junk: bool,
    named: Option<String>,
    query: Option<&str>,
) -> Result<MailFolder, &'static str> {
    let searching = query.is_some_and(|q| !q.trim().is_empty());
    match (junk, named) {
        (true, Some(_)) => Err("use either --junk or --folder <name>, not both"),
        (true, None) => Ok(MailFolder::Junk),
        (false, Some(name)) => Ok(MailFolder::Named(name)),
        (false, None) if searching => Ok(MailFolder::All),
        (false, None) => Ok(MailFolder::Inbox),
    }
}

/// Newest-first summaries for owned addresses (`k2 mail messages`).
/// Params: `project` (required) · `address` (optional; default = all
/// the caller's addresses) · `unread` · `limit` (default 25, max 200)
/// · `offset` (pagination cursor; response carries `nextOffset` when a
/// page is full) · `query` (subject AND body) · `from` (From header
/// address + display name, §11.1.8) · `since`/`before` (date window:
/// YYYY-MM-DD or a relative age like 7d/24h/30m) · `folder` (a mailbox
/// other than the Inbox) / `junk` (the Junk/Spam folder). Summaries
/// only — no bodies ride this route.
pub fn handle_messages(params: &HashMap<String, String>) -> CliResponse {
    // Wave 0: principal-or-claim identity (stamped scoped principal wins
    // over client project= / K2_PROJECT_PATH).
    let (_path, project_id) = match crate::mail::identity::resolve_caller_params(params) {
        Ok(v) => v,
        Err(resp) => {
            if crate::caller_workspace::principal_from_params(params).is_none()
                && crate::cli::need_project(params).is_err()
            {
                return error_response(
                    "400 Bad Request",
                    "usage",
                    "missing 'project' (workspace name | path | UUID)",
                );
            }
            return resp;
        }
    };
    let limit: usize = match params.get("limit").map(|v| v.parse::<usize>()) {
        None => DEFAULT_PAGE,
        Some(Ok(n)) if n >= 1 => n.min(MAX_PAGE), // clamp to the per-page ceiling
        _ => {
            return error_response(
                "400 Bad Request",
                "usage",
                &format!("invalid 'limit' — a number from 1 to {MAX_PAGE} (default {DEFAULT_PAGE})"),
            )
        }
    };
    // Pagination cursor (§ triage): 0-based offset into the newest-first
    // list — an agent walks a large mailbox by re-calling with the
    // `nextOffset` we return.
    let offset: usize = match params.get("offset").map(|v| v.parse::<usize>()) {
        None => 0,
        Some(Ok(n)) => n,
        Some(Err(_)) => {
            return error_response(
                "400 Bad Request",
                "usage",
                "invalid 'offset' — a whole number (0 = first page; use the nextOffset we return)",
            )
        }
    };
    // Date window: `since`/`before` accept YYYY-MM-DD or a relative age
    // (7d/24h/30m). These are the read filter's OWN window — distinct
    // from the wait grace boundary.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let after_unix = match params.get("since").map(|s| messages::parse_date_bound(s, now)) {
        None => None,
        Some(Ok(t)) => Some(t),
        Some(Err(hint)) => return error_response("400 Bad Request", "usage", &hint),
    };
    let before_unix = match params.get("before").map(|s| messages::parse_date_bound(s, now)) {
        None => None,
        Some(Ok(t)) => Some(t),
        Some(Err(hint)) => return error_response("400 Bad Request", "usage", &hint),
    };
    // Folder selection: `--junk` convenience OR an explicit `--folder`
    // (never both); a search with neither looks in every folder.
    let folder = match messages_folder(
        crate::cli::bool_param(params, "junk"),
        crate::cli::opt_param(params, "folder"),
        crate::cli::opt_param(params, "query").as_deref(),
    ) {
        Ok(f) => f,
        Err(hint) => return error_response("400 Bad Request", "usage", hint),
    };
    // Did the caller name ONE explicit address? That path surfaces an
    // error directly; the all-inbox sweep (no address) degrades per
    // inbox instead (#31.4).
    let explicit_address = params
        .get("address")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .is_some();
    let watch = match watch_list(&project_id, params.get("address").map(String::as_str)) {
        Ok(w) => w,
        Err(resp) => return resp,
    };
    if watch.is_empty() {
        // Nothing minted yet — an empty inbox, not an error (and no
        // engine dial: readable even while the server is down).
        return ok_json(serde_json::json!({ "ok": true, "messages": [], "count": 0 }));
    }
    let filter = messages::ListFilter {
        unread_only: crate::cli::bool_param(params, "unread"),
        query: crate::cli::opt_param(params, "query"),
        // #38: never treat identity stamp `from=` as a From: filter.
        from: mail_from_filter(params),
        since_unix: None,
        after_unix,
        before_unix,
        folder,
        offset,
    };
    // D1: do NOT mutate `filter` here — that would 30d-cap hosted JMAP.
    // Detect linked IMAP from the watch list; apply the window inside
    // IMAP `list_inbox`, and only then attach JSON `searchWindow`.
    let any_linked_imap = watch.iter().any(|w| {
        messages::backend_for_address(&w.address) == MailBackend::ExternalImap
    });
    let mut search_window: Option<external_imap::LinkedSearchWindow> = None;
    if any_linked_imap {
        match external_imap::linked_list_search_window(&filter, now) {
            Ok(w) => search_window = w,
            Err(e) => return list_error_response(e),
        }
    }
    let mut shaped: Vec<(i64, serde_json::Value)> = Vec::new();
    // A backend that returns a FULL page may have more behind it — the
    // cursor's "there is a next page" signal (exact for one inbox; a
    // safe over-estimate when the sweep merges several).
    let mut maybe_more = false;
    // #31.4: the all-inbox sweep DEGRADES per inbox — one inbox's engine
    // fault, credential expiry, or auth blip must not sink the whole read.
    // A single EXPLICIT address still surfaces its error directly (the
    // `explicit_address` early-returns below preserve S3 behavior).
    let mut inbox_errors: Vec<serde_json::Value> = Vec::new();
    // An every-folder search that couldn't search every folder of an
    // inbox says so per inbox, found or not (0.47.6).
    let mut searched_folders: Vec<serde_json::Value> = Vec::new();
    // #38: track whether ANY backend list completed (Ok) so a total
    // failure cannot look like a successful empty inbox.
    let mut lists_ok: usize = 0;
    for w in &watch {
        let backend = match backend_for(&w.address) {
            Ok(b) => b,
            Err(resp) => {
                if explicit_address {
                    return resp;
                }
                inbox_errors.push(inbox_error_json(&w.address, &resp));
                continue;
            }
        };
        let summaries = match backend.list_inbox(&w.account_id, &filter, limit) {
            Ok(s) => {
                lists_ok += 1;
                s
            }
            Err(e) => {
                if explicit_address {
                    return list_error_response(e);
                }
                inbox_errors.push(inbox_error_json(&w.address, &list_error_response(e)));
                continue;
            }
        };
        if summaries.len() >= limit {
            maybe_more = true;
        }
        if filter.folder == MailFolder::All {
            if let Some(note) = backend.every_folder_note(&w.account_id) {
                searched_folders.push(serde_json::json!({ "address": w.address, "folder": "INBOX", "note": note }));
            }
        }
        for s in &summaries {
            shaped.push((
                messages::iso_to_unix(&s.received_at),
                messages::shape_summary_json(&w.address, s),
            ));
        }
    }
    // #38: if every watched inbox errored (no successful list), surface
    // a hard error — never `{count:0, ok:true}` for "all backends failed".
    // Agents branch on exit code; silent empty teaches the wrong fix.
    if lists_ok == 0 && !inbox_errors.is_empty() {
        let first = inbox_errors.first().cloned().unwrap_or_else(|| {
            serde_json::json!({"code": "engine", "hint": "all inboxes failed to list"})
        });
        let code = first
            .get("code")
            .and_then(|c| c.as_str())
            .unwrap_or("engine");
        let hint = first
            .get("hint")
            .and_then(|h| h.as_str())
            .unwrap_or("all inboxes failed to list messages");
        let status = if code == "not_ready" {
            "503 Service Unavailable"
        } else if code == "usage" {
            "400 Bad Request"
        } else {
            "502 Bad Gateway"
        };
        return CliResponse {
            status,
            content_type: "application/json",
            body: serde_json::json!({
                "ok": false,
                "error": {
                    "code": code,
                    "hint": format!(
                        "{hint} ({} inbox(es) failed; none returned a list)",
                        inbox_errors.len()
                    ),
                },
                "inboxErrors": inbox_errors,
            })
            .to_string(),
        };
    }
    // Merge across addresses newest-first, then apply the limit.
    shaped.sort_by(|a, b| b.0.cmp(&a.0));
    shaped.truncate(limit);
    let list: Vec<serde_json::Value> = shaped.into_iter().map(|(_, v)| v).collect();
    let mut body = serde_json::json!({ "ok": true, "count": list.len(), "messages": list });
    if maybe_more {
        // The next page cursor — the CLI prints a "more:" hint from it.
        body["nextOffset"] = serde_json::json!(offset + limit);
    }
    if !inbox_errors.is_empty() {
        // Partial success: the healthy inboxes' messages rode above; the
        // ones that failed are named here (address + code + hint) so the
        // caller can act without the whole call 5xx-ing.
        body["inboxErrors"] = serde_json::json!(inbox_errors);
    }
    if let Some(w) = search_window {
        body["searchWindow"] = w.to_json();
    }
    if !searched_folders.is_empty() {
        body["searchedFolders"] = serde_json::json!(searched_folders);
    }
    ok_json(body)
}

// ── GET /cli/mail/read ──────────────────────────────────────────────────

/// One full message by id (§8.1 shape, §11.1.6: marks read). Params:
/// `project` + `id` (required) · `html` (include the wrapped HTML
/// body) · `raw` (the RFC 822 blob, base64 — still marks read).
pub fn handle_read(params: &HashMap<String, String>) -> CliResponse {
    let project = match crate::cli::need_project(params) {
        Ok(p) => p,
        Err(_) => {
            return error_response(
                "400 Bad Request",
                "usage",
                "missing 'project' (workspace name | path | UUID)",
            )
        }
    };
    let Some(token) = params.get("id").map(String::as_str).filter(|s| !s.is_empty()) else {
        return error_response(
            "400 Bad Request",
            "usage",
            concat!("missing 'id' — a message id from '", cli_name!(), " mail messages'"),
        );
    };
    let (_path, project_id) = match resolve_caller(&project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id, email_id) = match owned_message(&project_id, token) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match backend_for(&address) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    // OA0: only the mailbox's own reader (its agent, or its person) marks
    // mail read; anyone else (a Member on the agent tab, an Owner or Admin
    // in someone's mailbox) reads without changing it. `fetch_full` is a
    // peek on every backend (JMAP Email/get, IMAP BODY.PEEK[], Graph GET).
    let mark = crate::mail::mailbox_guard::may_mark_seen(&address);
    if crate::cli::bool_param(params, "raw") {
        // Every read gate above has passed; only now may the shared
        // fetch / cache answer.
        return read_raw_with_backend(backend.as_ref(), &account_id, &email_id, token, mark);
    }
    // Linked IMAP: one session (FETCH then STORE). Two round-trips
    // STATUS-storm Gmail (dozens of labels) and blow the CLI's 30s.
    let fetched = if mark {
        backend.fetch_full_and_mark_seen(&account_id, &email_id)
    } else {
        backend.fetch_full(&account_id, &email_id)
    };
    let full = match fetched {
        Ok(Some(f)) => f,
        // The backend not knowing the id answers the same masked
        // not_found as a foreign id.
        Ok(None) => {
            return error_response(
                "404 Not Found",
                "not_found",
                &format!("no message '{token}' in this workspace"),
            )
        }
        Err(hint) => return read_error_response(ReadError::Engine(hint)),
    };
    let include_html = crate::cli::bool_param(params, "html");
    ok_json(serde_json::json!({
        "ok": true,
        "message": messages::shape_full_json(&address, &full, include_html, &backend.auth_authority()),
        // OA0: false when someone other than the mailbox's own reader opened
        // it, so the agent tab keeps showing it unread.
        "markedRead": mark,
    }))
}

/// The `--raw` half of [`handle_read`], over any backend (tests pass a
/// fake). The caller has passed every read gate. Reads of one message
/// share one fetch and a short-lived cache ([`raw_read`]); a reader that
/// should mark the message read but got bytes from a fetch that did not
/// marks it here.
fn read_raw_with_backend(
    backend: &dyn ReadBackend,
    account_id: &str,
    email_id: &str,
    token: &str,
    mark: bool,
) -> CliResponse {
    let reads = raw_read::raw_reads();
    let key = raw_read::RawKey::new(account_id, email_id);
    let fetched = match reads.read(&key, mark, || backend.fetch_raw_message(account_id, email_id, mark)) {
        Ok(f) => f,
        Err(hint) => return read_error_response(ReadError::Engine(hint)),
    };
    let bytes = match fetched.message.as_ref() {
        raw_read::RawMessage::Bytes(b) => b,
        // The backend not knowing the id answers the same masked
        // not_found as a foreign id.
        raw_read::RawMessage::NotFound => {
            return error_response(
                "404 Not Found",
                "not_found",
                &format!("no message '{token}' in this workspace"),
            )
        }
        raw_read::RawMessage::NoBlob => {
            return error_response(
                "502 Bad Gateway",
                "engine",
                "the server exposed no raw blob for this message",
            )
        }
    };
    if mark && !fetched.marked {
        if let Err(hint) = backend.mark_seen(account_id, email_id) {
            return read_error_response(ReadError::Engine(hint));
        }
        reads.note_marked(&key);
    }
    ok_json(serde_json::json!({
        "ok": true,
        "id": token,
        "rawBase64": B64.encode(bytes),
        "markedRead": mark,
    }))
}

// ── GET /cli/mail/attachments ───────────────────────────────────────────

/// Attachment size ceiling for `--get` (matches the fs layer's 100 MB
/// single-shot cap — the daemon never buffers more than this for one
/// attachment).
const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;

/// List a message's attachments, or (`?get=<n>&out=<path>`) fetch one.
/// `get` is 1-BASED (§11.1.11). SECURITY (§10): `out` resolves inside
/// the calling workspace's root — absolute paths, traversal, and
/// symlink escapes are refused; the daemon writes the bytes and does
/// NOTHING else with them. Listing does not mark the message read.
pub fn handle_attachments(params: &HashMap<String, String>) -> CliResponse {
    let project = match crate::cli::need_project(params) {
        Ok(p) => p,
        Err(_) => {
            return error_response(
                "400 Bad Request",
                "usage",
                "missing 'project' (workspace name | path | UUID)",
            )
        }
    };
    let Some(token) = params.get("id").map(String::as_str).filter(|s| !s.is_empty()) else {
        return error_response(
            "400 Bad Request",
            "usage",
            concat!("missing 'id' — a message id from '", cli_name!(), " mail messages'"),
        );
    };
    // Validate the get/out pair BEFORE any identity/engine work.
    let get_n: Option<usize> = match params.get("get").map(|v| v.parse::<usize>()) {
        None => None,
        Some(Ok(n)) if n >= 1 => Some(n),
        _ => {
            return error_response(
                "400 Bad Request",
                "usage",
                "invalid 'get' — the 1-based attachment number from the list",
            )
        }
    };
    let out = crate::cli::opt_param(params, "out");
    if get_n.is_some() && out.as_deref().map(str::trim).unwrap_or("").is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'out' — the workspace-relative path to write the attachment to",
        );
    }
    let (path, project_id) = match resolve_caller(&project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id, email_id) = match owned_message(&project_id, token) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // Path shape is refused before the engine dials (cheap + testable).
    // 0.46.3: a folder `--out` (existing, or ending in `/`) is resolved
    // HERE too, so a bad one answers at once instead of after a download.
    let target = match get_n {
        Some(_) => match messages::resolve_out_target(&path, out.as_deref().unwrap_or("")) {
            Ok(t) => Some(t),
            Err(hint) => return error_response("400 Bad Request", "usage", &hint),
        },
        None => None,
    };
    // 0.46.3: one download per attachment at a time, and a small cap per
    // workspace. The daemon keeps working after a CLI call times out (the
    // blocking worker is not cancelled when the socket closes), so
    // retries used to stack up full downloads against the same mailbox.
    let _slot = match get_n {
        Some(n) => match AttachmentFetchSlot::try_acquire(&project_id, token, n) {
            Ok(slot) => Some(slot),
            Err(resp) => return resp,
        },
        None => None,
    };
    let backend = match backend_for(&address) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let get = get_n.zip(target);
    attachments_with_backend(backend.as_ref(), &account_id, &email_id, token, get)
}

/// Max attachment downloads running at once for one workspace.
const MAX_CONCURRENT_ATTACHMENT_FETCHES: usize = 2;

/// In-flight `attachments --get` downloads: (workspace, message token,
/// 1-based index).
fn active_attachment_fetches() -> &'static Mutex<Vec<(String, String, usize)>> {
    static FETCHES: OnceLock<Mutex<Vec<(String, String, usize)>>> = OnceLock::new();
    FETCHES.get_or_init(|| Mutex::new(Vec::new()))
}

/// RAII slot for one attachment download. Held for the whole fetch +
/// write, so it frees when the worker finishes, even if the caller has
/// long since timed out and gone.
struct AttachmentFetchSlot {
    key: (String, String, usize),
}

impl AttachmentFetchSlot {
    fn try_acquire(project_id: &str, token: &str, n: usize) -> Result<Self, CliResponse> {
        let key = (project_id.to_string(), token.to_string(), n);
        let mut active = active_attachment_fetches()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if active.contains(&key) {
            return Err(error_response(
                "409 Conflict",
                "busy",
                &format!(
                    "attachment #{n} of {token} is still downloading from an earlier call (the \
                     daemon keeps going after the CLI stops waiting) and writes to the --out \
                     path that call gave. Wait, check for that file, and retry only if it is \
                     not there once this answer stops being busy"
                ),
            ));
        }
        let running = active.iter().filter(|k| k.0 == key.0).count();
        if running >= MAX_CONCURRENT_ATTACHMENT_FETCHES {
            return Err(error_response(
                "429 Too Many Requests",
                "rate_limited",
                &format!(
                    "{running} attachment downloads are already running for this workspace \
                     (max {MAX_CONCURRENT_ATTACHMENT_FETCHES}) — wait for them to finish, then retry"
                ),
            ));
        }
        active.push(key.clone());
        Ok(Self { key })
    }
}

impl Drop for AttachmentFetchSlot {
    fn drop(&mut self) {
        let mut active = active_attachment_fetches()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(i) = active.iter().position(|k| *k == self.key) {
            active.swap_remove(i);
        }
    }
}

/// The engine half of [`handle_attachments`], over any backend (tests
/// pass a fake). `get` = the 1-based index and the resolved target.
fn attachments_with_backend(
    backend: &dyn ReadBackend,
    account_id: &str,
    email_id: &str,
    token: &str,
    get: Option<(usize, messages::OutTarget)>,
) -> CliResponse {
    let full = match backend.fetch_full(account_id, email_id) {
        Ok(Some(f)) => f,
        Ok(None) => {
            return error_response(
                "404 Not Found",
                "not_found",
                &format!("no message '{token}' in this workspace"),
            )
        }
        Err(hint) => return attachment_fetch_error(hint),
    };
    let Some((n, target)) = get else {
        let list: Vec<serde_json::Value> = full
            .attachments
            .iter()
            .enumerate()
            .map(|(i, a)| messages::attachment_json(i, a))
            .collect();
        return ok_json(serde_json::json!({
            "ok": true,
            "id": token,
            "count": list.len(),
            "attachments": list,
        }));
    };
    let Some(meta) = full.attachments.get(n - 1) else {
        return error_response(
            "404 Not Found",
            "not_found",
            &format!(
                "no attachment #{n} — this message has {} (1-based)",
                full.attachments.len()
            ),
        );
    };
    if meta.size > MAX_ATTACHMENT_BYTES {
        return error_response(
            "400 Bad Request",
            "usage",
            &format!("attachment #{n} is larger than the 100 MB fetch cap"),
        );
    }
    let name = meta.filename.clone().unwrap_or_else(|| format!("attachment-{n}"));
    // A folder target: the daemon names the file and never overwrites one
    // that is already there (checked here, before the download, and again
    // atomically at write time).
    let (dest, daemon_named) = match target {
        messages::OutTarget::File(p) => (p, false),
        messages::OutTarget::Dir(dir) => {
            let dest = dir.join(messages::safe_attachment_filename(meta.filename.as_deref(), n));
            if std::fs::symlink_metadata(&dest).is_ok() {
                return exists_response(n, &dest);
            }
            (dest, true)
        }
    };
    let bytes = match backend.fetch_blob(account_id, &meta.blob_id, &name, &meta.mime) {
        Ok(b) => b,
        Err(hint) => return attachment_fetch_error(hint),
    };
    let written = if daemon_named {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes))
    } else {
        std::fs::write(&dest, &bytes)
    };
    if let Err(e) = written {
        if daemon_named && e.kind() == std::io::ErrorKind::AlreadyExists {
            return exists_response(n, &dest);
        }
        return error_response(
            "500 Internal Server Error",
            "write_failed",
            &format!(
                "downloaded attachment #{n} but could not write it to {}: {e} — nothing was \
                 saved; pick another --out path",
                dest.display()
            ),
        );
    }
    ok_json(serde_json::json!({
        "ok": true,
        "id": token,
        "index": n,
        "filename": name,
        "mime": meta.mime,
        "bytes": bytes.len(),
        "wrote": dest.to_string_lossy(),
    }))
}

fn exists_response(n: usize, dest: &std::path::Path) -> CliResponse {
    error_response(
        "409 Conflict",
        "exists",
        &format!(
            "{} already exists — attachment #{n} was not written. Pass a file path to --out \
             to choose the name (a file path is overwritten)",
            dest.display()
        ),
    )
}

// ── GET /cli/mail/wait ──────────────────────────────────────────────────

/// Max concurrent `wait` long-polls per workspace (pre-mortem #10:
/// per-agent limits wired from day one — an agent loops ONE wait, it
/// never fans out dozens).
const MAX_CONCURRENT_WAITS: usize = 4;

fn active_waits() -> &'static Mutex<HashMap<String, usize>> {
    static WAITS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    WAITS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// RAII slot in the per-workspace concurrent-wait counter.
pub(crate) struct WaitSlot {
    project_id: String,
}

impl WaitSlot {
    pub(crate) fn try_acquire(project_id: &str) -> Option<Self> {
        let mut map = active_waits().lock().unwrap_or_else(|p| p.into_inner());
        let n = map.entry(project_id.to_string()).or_insert(0);
        if *n >= MAX_CONCURRENT_WAITS {
            return None;
        }
        *n += 1;
        Some(Self { project_id: project_id.to_string() })
    }
}

impl Drop for WaitSlot {
    fn drop(&mut self) {
        let mut map = active_waits().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = map.get_mut(&self.project_id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                map.remove(&self.project_id);
            }
        }
    }
}

/// Long-poll for a matching incoming message (§8.2). Params: `project`
/// (required) · `to` (an owned address; default all) · `from`
/// (substring, address + display name) · `subject` (substring) ·
/// `timeout` (secs, default 300, max 900). Match → 200
/// `{ok, timedOut:false, message}` with the FULL message in read
/// format, marked read (§11.1.6); timeout → 200 `{ok, timedOut:true}`
/// (CLI exit 2). The request is HELD — the dispatcher runs this in
/// `spawn_blocking`.
pub fn handle_wait(params: &HashMap<String, String>) -> CliResponse {
    let project = match crate::cli::need_project(params) {
        Ok(p) => p,
        Err(_) => {
            return error_response(
                "400 Bad Request",
                "usage",
                "missing 'project' (workspace name | path | UUID)",
            )
        }
    };
    let timeout_secs: u64 = match params.get("timeout").map(|v| v.parse::<u64>()) {
        None => messages::WAIT_DEFAULT_TIMEOUT_SECS,
        Some(Ok(n)) if (1..=messages::WAIT_MAX_TIMEOUT_SECS).contains(&n) => n,
        Some(Ok(n)) if n > messages::WAIT_MAX_TIMEOUT_SECS => {
            return error_response(
                "400 Bad Request",
                "usage",
                &format!(
                    "timeout is capped at {} s per call — loop wait calls for longer \
                     (the blessed pattern, §11.1.6)",
                    messages::WAIT_MAX_TIMEOUT_SECS
                ),
            )
        }
        _ => {
            return error_response(
                "400 Bad Request",
                "usage",
                "invalid 'timeout' — seconds from 1 to 900 (default 300)",
            )
        }
    };
    let (_path, project_id) = match resolve_caller(&project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let watch = match watch_list(&project_id, params.get("to").map(String::as_str)) {
        Ok(w) => w,
        Err(resp) => return resp,
    };
    if watch.is_empty() {
        return error_response(
            "404 Not Found",
            "not_found",
            concat!("this workspace has no active mail addresses — mint one with '", cli_name!(), " hostmail create' \
             before waiting"),
        );
    }
    let Some(_slot) = WaitSlot::try_acquire(&project_id) else {
        return error_response(
            "429 Too Many Requests",
            "rate_limited",
            &format!(
                "this workspace already has {MAX_CONCURRENT_WAITS} wait calls open — \
                 loop ONE '{CLI_NAME} mail wait', don't fan out"
            ),
        );
    };
    // §17.5: EVERY watched address resolves its own backend through
    // the seam — since S9 a workspace can watch local Stalwart
    // addresses and external IMAP inboxes in the same wait.
    let mut backends: Vec<Box<dyn ReadBackend>> = Vec::with_capacity(watch.len());
    for w in &watch {
        match backend_for(&w.address) {
            Ok(b) => backends.push(b),
            Err(resp) => return resp,
        }
    }
    let pairs: Vec<(&WatchAddress, &dyn ReadBackend)> = watch
        .iter()
        .zip(backends.iter().map(|b| b.as_ref()))
        .collect();
    let filters = messages::WaitFilters {
        // #38: same stamp-vs-filter collision as messages.
        from: mail_from_filter(params),
        subject: crate::cli::opt_param(params, "subject"),
    };
    let mut now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    };
    let mut sleep = |d: std::time::Duration| std::thread::sleep(d);
    match messages::wait_for_match(
        &pairs,
        &filters,
        timeout_secs,
        messages::WAIT_GRACE_SECS,
        messages::WAIT_POLL_SECS,
        &mut now,
        &mut sleep,
    ) {
        Ok(Some(message)) => ok_json(serde_json::json!({
            "ok": true,
            "timedOut": false,
            "message": message,
        })),
        Ok(None) => ok_json(serde_json::json!({ "ok": true, "timedOut": true })),
        Err(hint) => read_error_response(ReadError::Engine(hint)),
    }
}

// ── S11 MANAGEMENT + DELETE (move / flag / archive / delete / folders) ──
//
// These are workspace-token POSTs (agent verbs, like `draft`), gated by
// the ORTHOGONAL can_manage / can_delete caps (0081) — INDEPENDENT of the
// read/draft/send level. Every deny masks the SAME `not_found` a foreign
// address gets. DELETE is ALWAYS a MOVE to Trash — never an EXPUNGE.

/// §17.5 seam for MANAGEMENT: the same backends as reads, but exposing
/// the [`ManageBackend`] surface. `LocalStalwart` → the JMAP manage
/// backend; `ExternalImap` → the linked IMAP inbox + its vault
/// credential (mirrors [`backend_for`]).
pub(crate) fn manage_backend_for(address: &str) -> Result<Box<dyn ManageBackend>, CliResponse> {
    match messages::backend_for_address(address) {
        MailBackend::LocalStalwart => {
            let (client, _hostname) = domains::engine_from_db().map_err(|hint| {
                error_response("503 Service Unavailable", "not_ready", &hint)
            })?;
            Ok(Box::new(messages::StalwartManageBackend::new(client)))
        }
        MailBackend::ExternalImap => {
            let Some(row) = external::inbox_for_address(address) else {
                return Err(error_response(
                    "404 Not Found",
                    "not_found",
                    &format!("no address '{address}' in this workspace"),
                ));
            };
            crate::mail::capabilities::mail_scope_gate(&row, "mail.read")?;
            let secrets = crate::mail::secrets::FileSecretStore::default();
            let password = resolve_linked_password(&secrets, &row, address)?;
            Ok(Box::new(external::ExternalImapBackend::new(
                row,
                password,
                std::sync::Arc::new(external_imap::RealImapOps),
            )))
        }
        MailBackend::Graph => {
            // Microsoft Graph manage surface (move/flag/archive/delete-to-
            // DeletedItems/folder) — same row-only construction as reads;
            // the token is minted inside RealGraphHttp.
            let Some(row) = external::inbox_for_address(address) else {
                return Err(error_response(
                    "404 Not Found",
                    "not_found",
                    &format!("no address '{address}' in this workspace"),
                ));
            };
            crate::mail::capabilities::mail_scope_gate(&row, "mail.read")?;
            let http = std::sync::Arc::new(graph::RealGraphHttp::new(row.id.clone()));
            Ok(Box::new(graph::GraphBackend::new(row, http)))
        }
    }
}

/// Decode + MANAGE/DELETE-gate a message id → `(address, account_id,
/// email_id)`. `need_delete` picks the `can_delete` gate (whose
/// manage-but-no-delete deny is a TEACHING usage error, not masked —
/// the workspace already sees the inbox); otherwise `can_manage`. Every
/// other deny answers the masked message-level not_found.
fn managed_message(
    project_id: &str,
    token: &str,
    need_delete: bool,
) -> Result<(String, String, String), CliResponse> {
    let Some((address, email_id)) = messages::decode_message_id(token) else {
        return Err(error_response(
            "400 Bad Request",
            "usage",
            concat!("invalid message id — use an id from '", cli_name!(), " mail messages'"),
        ));
    };
    let masked = || {
        error_response(
            "404 Not Found",
            "not_found",
            &format!("no message '{token}' in this workspace"),
        )
    };
    let gate = if need_delete {
        access::can_delete(project_id, &address)
    } else {
        access::can_manage(project_id, &address)
    };
    match gate {
        Ok(inbox) => {
            let Some(account_id) = inbox.account_id else {
                return Err(masked());
            };
            Ok((inbox.address, account_id, email_id))
        }
        // can_delete's manage-but-no-delete teaching error surfaces as a
        // usage 400 (the caller can already see the inbox — nothing leaks).
        Err(ReadError::Usage(hint)) => Err(error_response("400 Bad Request", "usage", &hint)),
        Err(_) => Err(masked()),
    }
}

/// MANAGE-gate an inbox by ADDRESS (folder ops) → `(address,
/// account_id)`. Deny → masked not_found; malformed address → usage.
fn managed_inbox(project_id: &str, raw_address: &str) -> Result<(String, String), CliResponse> {
    match access::can_manage(project_id, raw_address) {
        Ok(inbox) => {
            let Some(account_id) = inbox.account_id else {
                return Err(error_response(
                    "502 Bad Gateway",
                    "engine",
                    &format!("address '{}' has no mailbox on the mail server", inbox.address),
                ));
            };
            Ok((inbox.address, account_id))
        }
        Err(ReadError::Usage(hint)) => Err(error_response("400 Bad Request", "usage", &hint)),
        Err(_) => Err(error_response(
            "404 Not Found",
            "not_found",
            &format!("no address '{raw_address}' in this workspace"),
        )),
    }
}

/// A destination folder string → [`MailFolder`] (Inbox/Junk/Named).
fn parse_dest_folder(name: &str) -> MailFolder {
    let t = name.trim();
    if t.eq_ignore_ascii_case("inbox") {
        MailFolder::Inbox
    } else if t.eq_ignore_ascii_case("junk") || t.eq_ignore_ascii_case("spam") {
        MailFolder::Junk
    } else {
        MailFolder::Named(t.to_string())
    }
}

fn need_project_body(project: &str) -> Result<(String, String), CliResponse> {
    if project.trim().is_empty() {
        return Err(error_response(
            "400 Bad Request",
            "usage",
            "missing 'project' (workspace name | path | UUID)",
        ));
    }
    resolve_caller(project)
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct MoveBody {
    project: String,
    id: String,
    folder: String,
}

/// POST `/cli/mail/move` — move a message to a folder (can_manage).
pub fn handle_move(body: &[u8]) -> CliResponse {
    let b: MoveBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}")),
    };
    if b.id.trim().is_empty() {
        return error_response("400 Bad Request", "usage", concat!("missing 'id' — a message id from '", cli_name!(), " mail messages'"));
    }
    if b.folder.trim().is_empty() {
        return error_response("400 Bad Request", "usage", "missing 'folder' — the destination folder name");
    }
    let (_path, project_id) = match need_project_body(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id, email_id) = match managed_message(&project_id, &b.id, false) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match manage_backend_for(&address) {
        Ok(x) => x,
        Err(resp) => return resp,
    };
    let resp = match backend.move_message(&account_id, &email_id, &parse_dest_folder(&b.folder)) {
        Ok(o) => ok_json(serde_json::json!({ "ok": true, "id": b.id, "folder": o.folder })),
        Err(e) => list_error_response(e),
    };
    // The message changed (place or flags): a later --raw read asks the server.
    raw_read::raw_reads().forget(&raw_read::RawKey::new(&account_id, &email_id));
    resp
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct FlagBody {
    project: String,
    id: String,
    read: Option<bool>,
    flagged: Option<bool>,
}

/// POST `/cli/mail/flag` — set/clear \Seen (read) / \Flagged
/// (flagged) on a message (can_manage). At least one of read/flagged.
pub fn handle_flag(body: &[u8]) -> CliResponse {
    let b: FlagBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}")),
    };
    if b.id.trim().is_empty() {
        return error_response("400 Bad Request", "usage", concat!("missing 'id' — a message id from '", cli_name!(), " mail messages'"));
    }
    if b.read.is_none() && b.flagged.is_none() {
        return error_response(
            "400 Bad Request",
            "usage",
            "nothing to change — pass at least one of read (--read/--unread) or flagged (--star/--unstar)",
        );
    }
    let (_path, project_id) = match need_project_body(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id, email_id) = match managed_message(&project_id, &b.id, false) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match manage_backend_for(&address) {
        Ok(x) => x,
        Err(resp) => return resp,
    };
    let resp = match backend.set_flags(&account_id, &email_id, b.read, b.flagged) {
        Ok(()) => ok_json(serde_json::json!({
            "ok": true, "id": b.id, "read": b.read, "flagged": b.flagged,
        })),
        Err(hint) => read_error_response(ReadError::Engine(hint)),
    };
    // The message changed (place or flags): a later --raw read asks the server.
    raw_read::raw_reads().forget(&raw_read::RawKey::new(&account_id, &email_id));
    resp
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct IdBody {
    project: String,
    id: String,
}

/// POST `/cli/mail/archive` — move a message to the Archive folder
/// (can_manage).
pub fn handle_archive(body: &[u8]) -> CliResponse {
    let b: IdBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}")),
    };
    if b.id.trim().is_empty() {
        return error_response("400 Bad Request", "usage", concat!("missing 'id' — a message id from '", cli_name!(), " mail messages'"));
    }
    let (_path, project_id) = match need_project_body(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id, email_id) = match managed_message(&project_id, &b.id, false) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match manage_backend_for(&address) {
        Ok(x) => x,
        Err(resp) => return resp,
    };
    let resp = match backend.archive_message(&account_id, &email_id) {
        Ok(o) => ok_json(serde_json::json!({ "ok": true, "id": b.id, "folder": o.folder })),
        Err(e) => list_error_response(e),
    };
    // The message changed (place or flags): a later --raw read asks the server.
    raw_read::raw_reads().forget(&raw_read::RawKey::new(&account_id, &email_id));
    resp
}

/// POST `/cli/mail/delete` — DELETE a message = move it to Trash
/// (can_delete; NEVER a permanent expunge).
pub fn handle_delete(body: &[u8]) -> CliResponse {
    let b: IdBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}")),
    };
    if b.id.trim().is_empty() {
        return error_response("400 Bad Request", "usage", concat!("missing 'id' — a message id from '", cli_name!(), " mail messages'"));
    }
    let (_path, project_id) = match need_project_body(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id, email_id) = match managed_message(&project_id, &b.id, true) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match manage_backend_for(&address) {
        Ok(x) => x,
        Err(resp) => return resp,
    };
    let resp = match backend.trash_message(&account_id, &email_id) {
        Ok(o) => ok_json(serde_json::json!({
            "ok": true, "id": b.id, "folder": o.folder, "trashed": true,
        })),
        Err(e) => list_error_response(e),
    };
    // The message changed (place or flags): a later --raw read asks the server.
    raw_read::raw_reads().forget(&raw_read::RawKey::new(&account_id, &email_id));
    resp
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct FolderCreateBody {
    project: String,
    address: String,
    name: String,
}

/// POST `/cli/mail/folder/create` — create a folder in an inbox
/// (can_manage).
pub fn handle_folder_create(body: &[u8]) -> CliResponse {
    let b: FolderCreateBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}")),
    };
    if b.address.trim().is_empty() {
        return error_response("400 Bad Request", "usage", concat!("missing 'address' — the inbox ('", cli_name!(), " mail inboxes')"));
    }
    if b.name.trim().is_empty() {
        return error_response("400 Bad Request", "usage", "missing 'name' — the folder to create");
    }
    let (_path, project_id) = match need_project_body(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id) = match managed_inbox(&project_id, &b.address) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match manage_backend_for(&address) {
        Ok(x) => x,
        Err(resp) => return resp,
    };
    match backend.folder_create(&account_id, b.name.trim()) {
        Ok(()) => ok_json(serde_json::json!({
            "ok": true, "address": address, "folder": b.name.trim(), "created": true,
        })),
        Err(hint) => read_error_response(ReadError::Engine(hint)),
    }
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct FolderRenameBody {
    project: String,
    address: String,
    from: String,
    to: String,
}

/// POST `/cli/mail/folder/rename` — rename a folder (can_manage).
pub fn handle_folder_rename(body: &[u8]) -> CliResponse {
    let b: FolderRenameBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}")),
    };
    if b.address.trim().is_empty() {
        return error_response("400 Bad Request", "usage", concat!("missing 'address' — the inbox ('", cli_name!(), " mail inboxes')"));
    }
    if b.from.trim().is_empty() || b.to.trim().is_empty() {
        return error_response("400 Bad Request", "usage", "rename needs 'from' and 'to' folder names");
    }
    let (_path, project_id) = match need_project_body(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id) = match managed_inbox(&project_id, &b.address) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match manage_backend_for(&address) {
        Ok(x) => x,
        Err(resp) => return resp,
    };
    match backend.folder_rename(&account_id, b.from.trim(), b.to.trim()) {
        Ok(()) => ok_json(serde_json::json!({
            "ok": true, "address": address, "from": b.from.trim(), "to": b.to.trim(), "renamed": true,
        })),
        Err(e) => list_error_response(e),
    }
}

/// GET `/cli/mail/folder/list?project=&address=` — list an inbox's
/// folders (can_manage).
pub fn handle_folder_list(params: &HashMap<String, String>) -> CliResponse {
    let project = match crate::cli::need_project(params) {
        Ok(p) => p,
        Err(_) => {
            return error_response(
                "400 Bad Request",
                "usage",
                "missing 'project' (workspace name | path | UUID)",
            )
        }
    };
    let Some(address) = params.get("address").map(String::as_str).filter(|s| !s.is_empty()) else {
        return error_response(
            "400 Bad Request",
            "usage",
            concat!("missing 'address' — the inbox to list folders for ('", cli_name!(), " mail inboxes')"),
        );
    };
    let (_path, project_id) = match resolve_caller(&project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let (address, account_id) = match managed_inbox(&project_id, address) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let backend = match manage_backend_for(&address) {
        Ok(x) => x,
        Err(resp) => return resp,
    };
    match backend.folder_list(&account_id) {
        Ok(folders) => ok_json(serde_json::json!({
            "ok": true, "address": address, "count": folders.len(), "folders": folders,
        })),
        Err(hint) => read_error_response(ReadError::Engine(hint)),
    }
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — validation + gating + masking + the no-server
// 503, no network (house rules); deep read/wait behavior lives in
// mail::messages with fakes.
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::brand::CLI_NAME;

    fn body_json(resp: &CliResponse) -> serde_json::Value {
        serde_json::from_str(&resp.body).expect("valid JSON body")
    }

    #[test]
    fn a_long_folder_list_in_an_error_is_cut_with_a_count() {
        let available: Vec<String> = (0..60).map(|i| format!("Folder {i}")).collect();
        let resp = list_error_response(ListError::UnknownFolder { requested: "Qoutes".into(), available });
        let hint = body_json(&resp)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("Folder 49") && !hint.contains("Folder 50,"), "{hint}");
        assert!(hint.contains("(+10 more"), "{hint}");
    }

    #[test]
    fn a_missing_message_on_a_move_is_404_not_found() {
        let resp = list_error_response(ListError::NotFound("gone".into()));
        assert_eq!(resp.status, "404 Not Found");
        assert_eq!(body_json(&resp)["error"]["code"], "not_found");
    }

    #[test]
    fn a_search_looks_in_every_folder_unless_a_folder_is_named() {
        // 0.47.6: `--query` alone searches every folder.
        assert_eq!(messages_folder(false, None, Some("quote 1142")), Ok(MailFolder::All));
        // A named folder or --junk narrows it, as before.
        assert_eq!(messages_folder(false, Some("inbox".into()), Some("q")), Ok(MailFolder::Named("inbox".into())));
        assert_eq!(messages_folder(true, None, Some("q")), Ok(MailFolder::Junk));
        // No search: the Inbox (a blank query is no search).
        assert_eq!(messages_folder(false, None, None), Ok(MailFolder::Inbox));
        assert_eq!(messages_folder(false, None, Some("  ")), Ok(MailFolder::Inbox));
        assert!(messages_folder(true, Some("Archive".into()), None).is_err());
    }

    /// Short names: they double as DOMAIN labels in seeded addresses
    /// (`mine@<name>.example`), and DNS labels cap at 63 chars.
    fn unique(label: &str) -> (String, String) {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let short = &id[..12];
        (
            format!("mmr-{label}-{short}"),
            format!("/tmp/mail-msg-routes-{label}-{}-{short}", std::process::id()),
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
        let _ = conn.execute(
            "DELETE FROM mail_addresses WHERE owner_project_id = ?1",
            rusqlite::params![project_id],
        );
        let _ = conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![project_id]);
    }

    fn seed_address(
        project_id: &str,
        address: &str,
        status: &str,
        stalwart_account_id: Option<&str>,
    ) {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, \
             owner_project_id, status, created_at) VALUES (?1, ?2, 'dom-x', ?3, ?4, ?5, 100)",
            rusqlite::params![id, address, stalwart_account_id, project_id, status],
        )
        .expect("seed address");
    }

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn mail_from_filter_drops_principal_stamp_collision() {
        // Identity stamp shape: principal_bound + from == project_id.
        let p = params(&[
            ("principal_bound", "1"),
            ("project_id", "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"),
            ("from", "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"),
        ]);
        assert_eq!(
            mail_from_filter(&p),
            None,
            "stamped agent uuid must not become IMAP From: filter"
        );
        // Real client --from survives.
        let p = params(&[
            ("principal_bound", "1"),
            ("project_id", "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"),
            ("from", "boss@example.com"),
        ]);
        assert_eq!(
            mail_from_filter(&p).as_deref(),
            Some("boss@example.com")
        );
        // Owner path (no principal_bound): from is always the filter.
        let p = params(&[("from", "boss@example.com")]);
        assert_eq!(
            mail_from_filter(&p).as_deref(),
            Some("boss@example.com")
        );
    }

    /// These tests assert the no-server 503 — hold the singleton lock
    /// and clear the `mail_server` row so a concurrently seeded row
    /// can't turn the assertion into a live engine dial (house rule:
    /// no network in tests).
    fn clear_mail_server() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute("DELETE FROM mail_server WHERE id = 1", []);
    }

    // ── messages ──

    #[test]
    fn messages_validates_scopes_and_answers_before_any_engine_dial() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        // Missing project → usage.
        let resp = handle_messages(&HashMap::new());
        assert_eq!(resp.status, "400 Bad Request");
        assert_eq!(body_json(&resp)["error"]["code"], "usage");

        // Unknown workspace → the shared 404 shape (identity resolves
        // before flag validation — a registered project is required to
        // exercise limit/usage checks).
        let resp = handle_messages(&params(&[("project", "no-such-workspace-xyz")]));
        assert_eq!(resp.status, "404 Not Found");

        let (name, path) = unique("messages");
        let project_id = insert_project(&name, &path);

        // Bad limit → usage (0 and non-numeric both die) on a registered ws.
        for bad in ["0", "abc"] {
            let resp = handle_messages(&params(&[("project", &path), ("limit", bad)]));
            assert_eq!(resp.status, "400 Bad Request", "limit={bad}");
        }

        // No addresses minted → an EMPTY inbox (200), never an error,
        // never an engine dial.
        let resp = handle_messages(&params(&[("project", &path)]));
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["ok"], true);
        assert_eq!(v["count"], 0);
        assert!(
            v.get("searchWindow").is_none(),
            "hosted/empty must not grow searchWindow: {v}"
        );

        // A FOREIGN address answers the masked not_found.
        let (name2, path2) = unique("messages-foreign");
        let project2 = insert_project(&name2, &path2);
        seed_address(&project2, &format!("theirs@{name2}.example"), "active", Some("acc-f"));
        let resp = handle_messages(&params(&[
            ("project", &path),
            ("address", &format!("theirs@{name2}.example")),
        ]));
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "not_found");

        // A RETIRED own address answers the same masked not_found.
        seed_address(&project_id, &format!("gone@{name}.example"), "retired", Some("acc-r"));
        let resp = handle_messages(&params(&[
            ("project", &path),
            ("address", &format!("gone@{name}.example")),
        ]));
        assert_eq!(resp.status, "404 Not Found");

        // An owned ACTIVE address with no mail server → 503 not_ready
        // with the Settings pointer (the §17.5 seam's not-ready path).
        seed_address(&project_id, &format!("mine@{name}.example"), "active", Some("acc-1"));
        let resp = handle_messages(&params(&[
            ("project", &path),
            ("address", &format!("mine@{name}.example")),
        ]));
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["error"]["code"], "not_ready");
        assert!(v["error"]["hint"].as_str().unwrap().contains("Settings → Cores → Email Hosting"), "{v}");

        cleanup_project(&project_id);
        cleanup_project(&project2);
    }

    /// #31.4 + #38: the ALL-INBOX sweep degrades per inbox when at least
    /// one list succeeds. When EVERY watched inbox fails, #38 hard-fails
    /// (never `{count:0, ok:true}` for total engine failure). An EXPLICIT
    /// single address still surfaces the error directly.
    #[test]
    fn all_inbox_sweep_degrades_per_inbox_instead_of_hard_failing() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        let (name, path) = unique("sweep");
        let project_id = insert_project(&name, &path);

        // Two owned ACTIVE hosted addresses. With no mail server up, each
        // one's backend is a 503 not_ready.
        let addr_a = format!("a@{name}.example");
        let addr_b = format!("b@{name}.example");
        seed_address(&project_id, &addr_a, "active", Some("acc-a"));
        seed_address(&project_id, &addr_b, "active", Some("acc-b"));

        // Single EXPLICIT address → the 503 surfaces DIRECTLY (the S3
        // single-address contract is preserved, no partial shape).
        let resp = handle_messages(&params(&[("project", &path), ("address", &addr_a)]));
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["error"]["code"], "not_ready");
        assert!(v.get("inboxErrors").is_none(), "single-address path never partial: {v}");

        // #38: all-inbox sweep where EVERY inbox fails → hard error
        // (not silent empty success). Both failures still named in
        // inboxErrors for agent debugging.
        let resp = handle_messages(&params(&[("project", &path)]));
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["code"], "not_ready");
        let errs = v["inboxErrors"].as_array().expect("inboxErrors array present");
        assert_eq!(errs.len(), 2, "both failing inboxes reported: {v}");
        let mut seen: Vec<&str> = errs.iter().map(|e| e["address"].as_str().unwrap()).collect();
        seen.sort();
        assert_eq!(seen, vec![addr_a.as_str(), addr_b.as_str()], "{v}");
        for e in errs {
            assert_eq!(e["code"], "not_ready", "{e}");
            assert!(!e["hint"].as_str().unwrap().is_empty(), "hint carries the reason: {e}");
        }

        cleanup_project(&project_id);
    }

    #[test]
    fn messages_validates_triage_flags_before_any_engine_dial() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        // Flag validation runs after identity resolve — use a registered
        // workspace so usage errors surface (unregistered paths 404 first).
        let (name0, path0) = unique("triage-flags");
        let project0 = insert_project(&name0, &path0);

        let resp = handle_messages(&params(&[("project", &path0), ("offset", "abc")]));
        assert_eq!(resp.status, "400 Bad Request");
        assert_eq!(body_json(&resp)["error"]["code"], "usage");

        for k in ["since", "before"] {
            let resp = handle_messages(&params(&[("project", &path0), (k, "yesteryear")]));
            assert_eq!(resp.status, "400 Bad Request", "{k}");
            assert_eq!(body_json(&resp)["error"]["code"], "usage");
        }

        let resp = handle_messages(&params(&[
            ("project", &path0),
            ("junk", "1"),
            ("folder", "Archive"),
        ]));
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("--junk or --folder"));
        cleanup_project(&project0);

        // A valid date window + folder on an addressless workspace is an
        // empty 200 (accepted, no engine dial) — and an over-cap limit
        // clamps rather than erroring.
        let (name, path) = unique("triage");
        let project_id = insert_project(&name, &path);
        let resp = handle_messages(&params(&[
            ("project", &path),
            ("since", "7d"),
            ("before", "2999-01-01"),
            ("folder", "Junk"),
            ("limit", "201"),
            ("offset", "50"),
        ]));
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["count"], 0);
        assert!(v.get("nextOffset").is_none(), "no cursor on an empty page");
        assert!(
            v.get("searchWindow").is_none(),
            "hosted JMAP must not 30d-cap or attach searchWindow: {v}"
        );
        cleanup_project(&project_id);
    }

    #[test]
    fn linked_imap_span_over_30d_is_400_usage_without_engine_dial() {
        let _g = crate::mail::mail_server_test_lock();
        let (name, path) = unique("span30");
        let project_id = insert_project(&name, &path);
        let address = format!("mine@{name}.example");
        let row_id = seed_linked_inbox(&project_id, &address);
        let resp = handle_messages(&params(&[
            ("project", &path),
            ("address", &address),
            ("since", "2017-03-01"),
            ("before", "2018-03-01"),
        ]));
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["error"]["code"], "usage");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("30 days"), "{hint}");
        cleanup_linked_inbox(&row_id);
        cleanup_project(&project_id);
    }

    #[test]
    fn linked_imap_since_2017_no_before_is_400_usage_without_engine_dial() {
        let _g = crate::mail::mail_server_test_lock();
        let (name, path) = unique("since2017");
        let project_id = insert_project(&name, &path);
        let address = format!("mine@{name}.example");
        let row_id = seed_linked_inbox(&project_id, &address);
        let resp = handle_messages(&params(&[
            ("project", &path),
            ("address", &address),
            ("since", "2017-03-01"),
        ]));
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["error"]["code"], "usage");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("2017-03-01"), "{hint}");
        assert!(hint.contains("through now"), "{hint}");
        assert!(hint.contains("pass --before"), "{hint}");
        assert!(hint.contains("within 30 days"), "{hint}");
        assert!(
            hint.contains("--since 2017-03-01 --before 2017-04-01"),
            "{hint}"
        );
        cleanup_linked_inbox(&row_id);
        cleanup_project(&project_id);
    }

    // ── read ──

    #[test]
    fn read_validates_ids_and_masks_foreign_messages() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        let resp = handle_read(&HashMap::new());
        assert_eq!(resp.status, "400 Bad Request");

        let (name, path) = unique("read");
        let project_id = insert_project(&name, &path);

        // Missing id → usage; malformed id → usage.
        let resp = handle_read(&params(&[("project", &path)]));
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"].as_str().unwrap().contains("id"));
        let resp = handle_read(&params(&[("project", &path), ("id", "garbage")]));
        assert_eq!(resp.status, "400 Bad Request");
        assert_eq!(body_json(&resp)["error"]["code"], "usage");

        // A WELL-FORMED id naming a foreign address → masked
        // message-level not_found (ownership precedes any engine work).
        let (name2, path2) = unique("read-foreign");
        let project2 = insert_project(&name2, &path2);
        let foreign_addr = format!("theirs@{name2}.example");
        seed_address(&project2, &foreign_addr, "active", Some("acc-f"));
        let token = messages::encode_message_id(&foreign_addr, "M1");
        let resp = handle_read(&params(&[("project", &path), ("id", &token)]));
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "not_found");
        // The masked hint names the TOKEN, never the address.
        assert!(
            !body_json(&resp)["error"]["hint"].as_str().unwrap().contains(&foreign_addr),
            "masked hint must not leak the address"
        );

        // An owned id with no mail server → 503 not_ready.
        let mine = format!("mine@{name}.example");
        seed_address(&project_id, &mine, "active", Some("acc-1"));
        let token = messages::encode_message_id(&mine, "M1");
        let resp = handle_read(&params(&[("project", &path), ("id", &token)]));
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);

        cleanup_project(&project_id);
        cleanup_project(&project2);
    }

    // ── attachments ──

    #[test]
    fn attachments_validate_get_out_and_reject_escaping_paths_before_engine() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        let (name, path) = unique("attach");
        let project_id = insert_project(&name, &path);
        std::fs::create_dir_all(&path).expect("workspace root");
        let mine = format!("mine@{name}.example");
        seed_address(&project_id, &mine, "active", Some("acc-1"));
        let token = messages::encode_message_id(&mine, "M1");

        // get without out → usage.
        let resp = handle_attachments(&params(&[
            ("project", &path),
            ("id", &token),
            ("get", "1"),
        ]));
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"].as_str().unwrap().contains("out"));

        // get=0 / non-numeric → usage (1-based, §11.1.11).
        for bad in ["0", "x"] {
            let resp = handle_attachments(&params(&[
                ("project", &path),
                ("id", &token),
                ("get", bad),
                ("out", "a.bin"),
            ]));
            assert_eq!(resp.status, "400 Bad Request", "get={bad}");
        }

        // Escaping out-paths are refused BEFORE any engine dial (the
        // 400 here, not the 503 the engine would answer).
        for evil in ["../evil.bin", "/etc/evil.bin", "a/../../evil.bin"] {
            let resp = handle_attachments(&params(&[
                ("project", &path),
                ("id", &token),
                ("get", "1"),
                ("out", evil),
            ]));
            assert_eq!(resp.status, "400 Bad Request", "out={evil}: {}", resp.body);
            assert_eq!(body_json(&resp)["error"]["code"], "usage");
        }

        // A safe path proceeds to the engine → 503 without a server.
        let resp = handle_attachments(&params(&[
            ("project", &path),
            ("id", &token),
            ("get", "1"),
            ("out", "downloads/a.bin"),
        ]));
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);

        cleanup_project(&project_id);
        let _ = std::fs::remove_dir_all(&path);
    }

    /// One message with the given attachment names; counts blob fetches.
    struct AttachFake {
        names: Vec<Option<String>>,
        blob_fetches: std::sync::atomic::AtomicUsize,
    }

    impl AttachFake {
        fn new(names: &[Option<&str>]) -> Self {
            Self {
                names: names.iter().map(|n| n.map(str::to_string)).collect(),
                blob_fetches: std::sync::atomic::AtomicUsize::new(0),
            }
        }
        fn fetches(&self) -> usize {
            self.blob_fetches.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl ReadBackend for AttachFake {
        fn list_inbox(
            &self,
            _account_id: &str,
            _filter: &messages::ListFilter,
            _limit: usize,
        ) -> Result<Vec<crate::mail::jmap::EmailSummary>, ListError> {
            panic!("attachments never lists the inbox")
        }
        fn fetch_full(
            &self,
            _account_id: &str,
            email_id: &str,
        ) -> Result<Option<crate::mail::jmap::EmailFull>, String> {
            let s = messages::tests::summary(email_id, ("", "a@b.example"), "call", "2026-10-22");
            let mut full = messages::tests::full_from(&s);
            full.attachments = self
                .names
                .iter()
                .enumerate()
                .map(|(i, n)| crate::mail::jmap::AttachmentMeta {
                    blob_id: format!("B{}", i + 1),
                    filename: n.clone(),
                    mime: "audio/x-m4a".to_string(),
                    size: 16,
                })
                .collect();
            Ok(Some(full))
        }
        fn mark_seen(&self, _account_id: &str, _email_id: &str) -> Result<(), String> {
            panic!("attachments never marks read")
        }
        fn fetch_blob(
            &self,
            _account_id: &str,
            blob_id: &str,
            _name: &str,
            _mime: &str,
        ) -> Result<Vec<u8>, String> {
            self.blob_fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(format!("bytes-of-{blob_id}").into_bytes())
        }
    }

    fn temp_root(label: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "mail-attach-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).expect("temp root");
        dunce::canonicalize(&root).expect("canonical temp root")
    }

    fn get_into(
        fake: &AttachFake,
        root: &std::path::Path,
        out: &str,
        n: usize,
    ) -> CliResponse {
        let target = messages::resolve_out_target(&root.to_string_lossy(), out)
            .unwrap_or_else(|e| panic!("resolve {out}: {e}"));
        attachments_with_backend(fake, "acc-1", "M1", "tok", Some((n, target)))
    }

    #[test]
    fn attachment_get_into_a_folder_writes_folder_slash_name() {
        let root = temp_root("dir");
        std::fs::create_dir_all(root.join("calls")).unwrap();
        let fake = AttachFake::new(&[Some("call.m4a")]);
        let resp = get_into(&fake, &root, "calls/", 1);
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        // Joined part by part: the daemon reports the OS path ('\' on Windows).
        let wrote = root.join("calls").join("call.m4a");
        assert_eq!(body_json(&resp)["wrote"], wrote.to_string_lossy().as_ref());
        assert_eq!(std::fs::read(&wrote).unwrap(), b"bytes-of-B1");
        // Same folder without the slash: the file is there now, so the
        // daemon refuses to overwrite it and does not download again.
        let before = fake.fetches();
        let resp = get_into(&fake, &root, "calls", 1);
        assert_eq!(resp.status, "409 Conflict", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "exists");
        assert_eq!(fake.fetches(), before, "a refused write must not download");
        // A trailing-slash folder that does not exist is created.
        let resp = get_into(&fake, &root, "fresh/inbox/", 1);
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(std::fs::read(root.join("fresh/inbox/call.m4a")).unwrap(), b"bytes-of-B1");
        // A file path still overwrites (unchanged behaviour).
        std::fs::write(root.join("calls/keep.m4a"), b"old").unwrap();
        let resp = get_into(&fake, &root, "calls/keep.m4a", 1);
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(std::fs::read(root.join("calls/keep.m4a")).unwrap(), b"bytes-of-B1");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attachment_names_with_separators_are_sanitised_in_folder_mode() {
        let root = temp_root("names");
        let fake = AttachFake::new(&[Some("../../evil/x.m4a"), None, Some("..")]);
        let resp = get_into(&fake, &root, "in/", 1);
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(std::fs::read(root.join("in/_.._evil_x.m4a")).unwrap(), b"bytes-of-B1");
        assert!(!root.join("evil").exists(), "nothing may land outside the folder");
        let resp = get_into(&fake, &root, "in/", 2);
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(std::fs::read(root.join("in/attachment-2")).unwrap(), b"bytes-of-B2");
        let resp = get_into(&fake, &root, "in/", 3);
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(std::fs::read(root.join("in/attachment-3")).unwrap(), b"bytes-of-B3");
        let entries = std::fs::read_dir(root.join("in")).unwrap().count();
        assert_eq!(entries, 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attachment_write_failure_is_an_error_not_a_hang() {
        let root = temp_root("werr");
        std::fs::create_dir_all(root.join("folder")).unwrap();
        let fake = AttachFake::new(&[Some("call.m4a")]);
        // The 0.46.0 shape: the write target is a folder. The resolver now
        // turns that into folder mode, so force the raw file form here to
        // prove a failed write answers with a real error.
        let target = messages::OutTarget::File(root.join("folder"));
        let resp = attachments_with_backend(&fake, "acc-1", "M1", "tok", Some((1, target)));
        assert_eq!(resp.status, "500 Internal Server Error", "{}", resp.body);
        let err = &body_json(&resp)["error"];
        assert_eq!(err["code"], "write_failed");
        let hint = err["hint"].as_str().unwrap();
        assert!(hint.contains("could not write") && hint.contains("folder"), "{hint}");
        // A missing parent (removed after resolving) is an error too.
        let target = messages::OutTarget::File(root.join("gone/call.m4a"));
        let resp = attachments_with_backend(&fake, "acc-1", "M1", "tok", Some((1, target)));
        assert_eq!(resp.status, "500 Internal Server Error", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "write_failed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn attachment_folder_refusals_answer_before_the_engine() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        let (name, path) = unique("attdir");
        let project_id = insert_project(&name, &path);
        std::fs::create_dir_all(&path).expect("workspace root");
        std::fs::write(format!("{path}/note.txt"), b"x").unwrap();
        let mine = format!("mine@{name}.example");
        seed_address(&project_id, &mine, "active", Some("acc-1"));
        let token = messages::encode_message_id(&mine, "M1");
        let get = |n: &str, out: &str| {
            handle_attachments(&params(&[
                ("project", &path),
                ("id", &token),
                ("get", n),
                ("out", out),
            ]))
        };
        // A folder path over an existing file: 400 at once, no engine.
        let resp = get("1", "note.txt/");
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        // A good folder path proceeds to the engine (503: no server).
        let resp = get("1", "calls/");
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);

        // A retry while the same download runs answers busy at once.
        let held = AttachmentFetchSlot::try_acquire(&project_id, &token, 1)
            .unwrap_or_else(|_| panic!("first slot"));
        let resp = get("1", "calls/");
        assert_eq!(resp.status, "409 Conflict", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "busy");
        // A different attachment still runs (up to the per-workspace cap).
        let resp = get("2", "calls/");
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        let held2 = AttachmentFetchSlot::try_acquire(&project_id, &token, 2)
            .unwrap_or_else(|_| panic!("second slot"));
        let resp = get("3", "calls/");
        assert_eq!(resp.status, "429 Too Many Requests", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "rate_limited");
        // Slots free when the work ends.
        drop(held);
        drop(held2);
        let resp = get("1", "calls/");
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);

        cleanup_project(&project_id);
        let _ = std::fs::remove_dir_all(&path);
    }

    // ── wait ──

    #[test]
    fn wait_validates_timeout_requires_addresses_and_rate_limits() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        let resp = handle_wait(&HashMap::new());
        assert_eq!(resp.status, "400 Bad Request");

        let (name, path) = unique("wait");
        let project_id = insert_project(&name, &path);

        // Timeout bounds: >900 → capped-with-guidance usage; 0/garbage
        // → usage (checked before identity work).
        let resp = handle_wait(&params(&[("project", &path), ("timeout", "901")]));
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"].as_str().unwrap().contains("900"));
        for bad in ["0", "abc"] {
            let resp = handle_wait(&params(&[("project", &path), ("timeout", bad)]));
            assert_eq!(resp.status, "400 Bad Request", "timeout={bad}");
        }

        // No addresses → actionable not_found (never a 300 s hang).
        let resp = handle_wait(&params(&[("project", &path)]));
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
        assert!(body_json(&resp)["error"]["hint"]
            .as_str()
            .unwrap()
            .contains(&format!("{CLI_NAME} hostmail create")));

        // Foreign `to` → masked not_found.
        let (name2, path2) = unique("wait-foreign");
        let project2 = insert_project(&name2, &path2);
        seed_address(&project2, &format!("theirs@{name2}.example"), "active", Some("acc-f"));
        let resp = handle_wait(&params(&[
            ("project", &path),
            ("to", &format!("theirs@{name2}.example")),
        ]));
        assert_eq!(resp.status, "404 Not Found");

        // With an owned address: the slot cap answers 429 when the
        // workspace's 4 slots are held (pre-mortem #10); with a free
        // slot the engine's absence answers 503 (and the held slot was
        // RELEASED on that early return — drop-based).
        seed_address(&project_id, &format!("mine@{name}.example"), "active", Some("acc-1"));
        let _held: Vec<_> = (0..4)
            .map(|_| WaitSlot::try_acquire(&project_id).expect("slot"))
            .collect();
        assert!(WaitSlot::try_acquire(&project_id).is_none(), "cap enforced");
        let resp = handle_wait(&params(&[("project", &path)]));
        assert_eq!(resp.status, "429 Too Many Requests", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "rate_limited");
        drop(_held);
        let resp = handle_wait(&params(&[("project", &path)]));
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        let resp = handle_wait(&params(&[("project", &path)]));
        assert_eq!(resp.status, "503 Service Unavailable", "slot released on early return");

        cleanup_project(&project_id);
        cleanup_project(&project2);
    }

    // ── management + delete gating (0081) ──

    #[test]
    fn manage_verbs_validate_gate_on_caps_and_mask() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();

        // move: missing id / missing folder → usage.
        let resp = handle_move(br#"{"project":"/tmp/x"}"#);
        assert_eq!(resp.status, "400 Bad Request");
        assert_eq!(body_json(&resp)["error"]["code"], "usage");

        let (name, path) = unique("mmanage");
        let project_id = insert_project(&name, &path);
        let mine = format!("mine@{name}.example");
        seed_address(&project_id, &mine, "active", Some("acc-1"));
        let token = messages::encode_message_id(&mine, "M1");

        // move without a folder → usage.
        let resp = handle_move(
            serde_json::json!({ "project": path, "id": token }).to_string().as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");

        // Owned address but NO manage cap (default OFF) → masked
        // not_found, BEFORE any engine dial.
        let resp = handle_move(
            serde_json::json!({ "project": path, "id": token, "folder": "Archive" })
                .to_string().as_bytes(),
        );
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "not_found");
        // delete with no manage at all → masked (never leaks existence).
        let resp = handle_delete(
            serde_json::json!({ "project": path, "id": token }).to_string().as_bytes(),
        );
        assert_eq!(resp.status, "404 Not Found");

        // Grant manage (no delete): move now passes the gate → 503 (no
        // server); delete TEACHES (manage but no delete → usage 400).
        crate::mail::access::set_manage(&mine, &project_id, true, false).expect("manage on");
        let resp = handle_move(
            serde_json::json!({ "project": path, "id": token, "folder": "Archive" })
                .to_string().as_bytes(),
        );
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        let resp = handle_delete(
            serde_json::json!({ "project": path, "id": token }).to_string().as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "usage");

        // Enable delete → the delete gate passes → 503 (no server).
        crate::mail::access::set_manage(&mine, &project_id, true, true).expect("delete on");
        let resp = handle_delete(
            serde_json::json!({ "project": path, "id": token }).to_string().as_bytes(),
        );
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);

        // flag needs at least one of read/flagged.
        let resp = handle_flag(
            serde_json::json!({ "project": path, "id": token }).to_string().as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");

        // folder/list on the managed inbox reaches the engine → 503.
        let resp = handle_folder_list(&params(&[("project", &path), ("address", &mine)]));
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        // folder/list missing address → usage.
        let resp = handle_folder_list(&params(&[("project", &path)]));
        assert_eq!(resp.status, "400 Bad Request");

        cleanup_project(&project_id);
    }

    // ── M3: the vault seam never echoes a raw backend error ──

    /// A scripted vault whose `resolve` returns whatever shape the test
    /// wants — the point is to drive the `Err` arm deterministically.
    struct ScriptedVault(Result<Option<String>, String>);
    impl crate::mail::secrets::SecretStore for ScriptedVault {
        fn store(&self, _kind: &str, _secret: &str) -> Result<String, String> {
            unreachable!("linked inboxes use store_exact")
        }
        fn resolve(&self, _sref: &str) -> Result<Option<String>, String> {
            self.0.clone()
        }
        fn delete(&self, _sref: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn seed_linked_inbox(project_id: &str, address: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, \
             display_name, kind, host, port, tls, username, drafts_folder, status, created_at) \
             VALUES (?1, ?2, ?3, NULL, 'imap', 'imap.example.com', 993, 'implicit-tls', \
             ?3, NULL, 'connected', 100)",
            rusqlite::params![id, project_id, address],
        )
        .expect("seed linked inbox");
        id
    }

    #[test]
    fn linked_password_resolution_never_leaks_the_raw_vault_error() {
        let (name, path) = unique("vaultm3");
        let project_id = insert_project(&name, &path);
        let address = format!("mine@{name}.example");
        let row_id = seed_linked_inbox(&project_id, &address);
        let row = external::inbox_for_address(&address).expect("row");

        // A raw vault error carrying a filesystem path / keychain detail
        // must NOT reach the caller's hint (M3).
        let raw_leak = format!(
            "keychain read denied: /Users/rosita/Library/Keychains/login.keychain-db \
             (item mailext_{row_id})"
        );
        let resp = resolve_linked_password(
            &ScriptedVault(Err(raw_leak.clone())),
            &row,
            &address,
        )
        .expect_err("vault error → 503");
        assert_eq!(resp.status, "503 Service Unavailable");
        let v = body_json(&resp);
        assert_eq!(v["error"]["code"], "not_ready");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(!hint.contains("keychain"), "raw error leaked: {hint}");
        assert!(!hint.contains("/Users/"), "path leaked: {hint}");
        assert!(!hint.contains(&row_id), "row id leaked: {hint}");
        assert!(hint.contains("reconnect"), "generic reconnect guidance: {hint}");

        // A missing credential (Ok(None)) still teaches the same generic
        // reconnect story, and a present one flows through unchanged.
        let missing = resolve_linked_password(&ScriptedVault(Ok(None)), &row, &address)
            .expect_err("missing → 503");
        assert_eq!(missing.status, "503 Service Unavailable");
        assert!(body_json(&missing)["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("reconnect"));
        let Ok(pw) = resolve_linked_password(
            &ScriptedVault(Ok(Some("app-pw".to_string()))),
            &row,
            &address,
        ) else {
            panic!("a present credential should resolve to the password");
        };
        assert_eq!(pw, "app-pw");

        cleanup_linked_inbox(&row_id);
        cleanup_project(&project_id);
    }

    fn cleanup_linked_inbox(id: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute(
            "DELETE FROM mail_external_inboxes WHERE id = ?1",
            rusqlite::params![id],
        );
    }

    /// 0.46.17: a failed attachment fetch says whether a retry is worth it.
    #[test]
    fn a_failed_attachment_fetch_says_whether_to_retry() {
        let j = |r: &CliResponse| serde_json::from_str::<serde_json::Value>(&r.body).expect("json");
        let transient = attachment_fetch_error("FETCH: connection reset by peer".to_string());
        assert_eq!(transient.status, "502 Bad Gateway");
        assert_eq!(j(&transient)["error"]["retry"], "safe");
        assert!(j(&transient)["error"]["hint"].as_str().expect("hint").contains("nothing was written"));
        let refused = attachment_fetch_error(
            "Gmail rejected the OAuth access token (XOAUTH2 status 400) — the inbox must be re-linked".to_string(),
        );
        assert_eq!(j(&refused)["error"]["retry"], "after_relink");
        let busy = crate::mail::imap_guard::rewrite_response(attachment_fetch_error(crate::mail::imap_guard::busy_error(5)));
        assert_eq!(busy.status, "429 Too Many Requests");
        assert_eq!(j(&busy)["error"]["code"], "inbox_busy");
    }

    // ── read --raw: one download, shared and briefly cached ──

    /// A made-up message (no real mail in tests).
    const RAW_TEST_MESSAGE: &[u8] = b"From: a@sender.example\r\n\
To: b@reader.example\r\n\
Subject: Test fixture\r\n\
\r\n\
Fixture body.\r\n";

    /// Linked-IMAP double: counts every whole-message download and every
    /// mark, and can hold a download open until the test releases it.
    #[derive(Default)]
    struct CountingImap {
        downloads: std::sync::atomic::AtomicUsize,
        marks: std::sync::atomic::AtomicUsize,
        hold: Mutex<bool>,
        released: std::sync::Condvar,
        /// How many of the next downloads fail (a made-up IMAP error).
        failures: std::sync::atomic::AtomicUsize,
    }

    impl CountingImap {
        fn held() -> Self {
            Self { hold: Mutex::new(true), ..Self::default() }
        }
        fn release(&self) {
            *self.hold.lock().unwrap() = false;
            self.released.notify_all();
        }
        fn downloads(&self) -> usize {
            self.downloads.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn marks(&self) -> usize {
            self.marks.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn download(&self) -> Result<external::RawEmail, String> {
            use std::sync::atomic::Ordering;
            self.downloads.fetch_add(1, Ordering::SeqCst);
            let mut held = self.hold.lock().unwrap();
            while *held {
                held = self.released.wait(held).unwrap();
            }
            drop(held);
            if self
                .failures
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err("made-up IMAP failure".to_string());
            }
            Ok(external::RawEmail {
                received_at_iso: "2026-01-02T03:04:05Z".to_string(),
                unread: true,
                raw: RAW_TEST_MESSAGE.to_vec(),
            })
        }
    }

    impl external::ImapOps for CountingImap {
        fn check_connect(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
        ) -> Result<external::ConnectCheck, String> {
            panic!("a read never checks the connection")
        }
        fn list_inbox(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
            _filter: &messages::ListFilter,
            _limit: usize,
        ) -> Result<Vec<crate::mail::jmap::EmailSummary>, ListError> {
            panic!("a read never lists")
        }
        fn fetch_raw(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
            _uid_token: &str,
        ) -> Result<Option<external::RawEmail>, String> {
            self.download().map(Some)
        }
        fn mark_seen(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
            _uid_token: &str,
        ) -> Result<(), String> {
            self.marks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn fetch_raw_and_mark_seen(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
            _uid_token: &str,
        ) -> Result<Option<external::RawEmail>, String> {
            let raw = self.download()?;
            self.marks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(raw))
        }
        fn append_draft(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
            _folder: &str,
            _rfc822: &[u8],
        ) -> Result<(), String> {
            panic!("a read never appends")
        }
        fn find_by_message_id(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
            _folder: &str,
            _message_id: &str,
        ) -> Result<Vec<String>, String> {
            panic!("a read never looks for a draft")
        }
        fn manage(
            &self,
            _inbox: &k2_core::db::schema::MailExternalInbox,
            _password: &str,
            _op: &external::ManageOp,
        ) -> Result<messages::ManageOutcome, ListError> {
            panic!("a read never manages")
        }
    }

    /// A linked-IMAP backend over `ops`, with a fresh mailbox handle so
    /// tests never share cache entries.
    fn counting_backend(ops: std::sync::Arc<CountingImap>) -> (external::ExternalImapBackend, String) {
        let id = format!("raw-test-{}", uuid::Uuid::new_v4().simple());
        let row = external::tests::test_inbox(&id, "proj-raw", "reader@reader.example");
        (external::ExternalImapBackend::new(row, String::new(), ops), id)
    }

    /// Lets held downloads go even when an assert fails, so a thread
    /// scope can join its threads and the test fails instead of hanging.
    struct ReleaseOnDrop<'a>(&'a CountingImap);
    impl Drop for ReleaseOnDrop<'_> {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn raw_bytes(resp: &CliResponse) -> Vec<u8> {
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let b64 = body_json(resp)["rawBase64"].as_str().expect("rawBase64").to_string();
        base64::Engine::decode(&B64, b64).expect("base64")
    }

    #[test]
    fn raw_read_two_concurrent_reads_share_one_imap_fetch() {
        let ops = std::sync::Arc::new(CountingImap::held());
        let (backend, acct) = counting_backend(ops.clone());
        let key = raw_read::RawKey::new(&acct, "uid:7:1");
        let reads = raw_read::raw_reads();
        std::thread::scope(|s| {
            let _release = ReleaseOnDrop(&ops);
            let first = s.spawn(|| read_raw_with_backend(&backend, &acct, "uid:7:1", "tok", false));
            wait_until("the first read to start its fetch", || reads.joiners(&key) == Some(0));
            let second = s.spawn(|| read_raw_with_backend(&backend, &acct, "uid:7:1", "tok", false));
            wait_until("the second read to join it", || reads.joiners(&key) == Some(1));
            ops.release();
            let a = raw_bytes(&first.join().expect("first"));
            let b = raw_bytes(&second.join().expect("second"));
            assert_eq!(a, RAW_TEST_MESSAGE);
            assert_eq!(b, RAW_TEST_MESSAGE);
        });
        assert_eq!(ops.downloads(), 1, "two overlapping reads must share one IMAP full fetch");
    }

    #[test]
    fn raw_read_downloads_the_message_once() {
        for mark in [false, true] {
            let ops = std::sync::Arc::new(CountingImap::default());
            let (backend, acct) = counting_backend(ops.clone());
            let resp = read_raw_with_backend(&backend, &acct, "uid:7:2", "tok", mark);
            assert_eq!(raw_bytes(&resp), RAW_TEST_MESSAGE);
            assert_eq!(body_json(&resp)["markedRead"], mark);
            assert_eq!(body_json(&resp)["id"], "tok");
            assert_eq!(ops.downloads(), 1, "mark={mark}: --raw must download the message once, not twice");
            assert_eq!(ops.marks(), usize::from(mark), "mark={mark}");
        }
    }

    #[test]
    fn raw_read_cache_hit_within_the_ttl_does_no_fetch() {
        let ops = std::sync::Arc::new(CountingImap::default());
        let (backend, acct) = counting_backend(ops.clone());
        let first = read_raw_with_backend(&backend, &acct, "uid:7:3", "tok", false);
        let again = read_raw_with_backend(&backend, &acct, "uid:7:3", "tok", false);
        assert_eq!(raw_bytes(&first), raw_bytes(&again));
        assert_eq!(ops.downloads(), 1, "a read within the TTL must come from the cache");
        // A reader who marks mail read, served from the cache, still
        // marks it (the cached fetch did not), once.
        let marked = read_raw_with_backend(&backend, &acct, "uid:7:3", "tok", true);
        assert_eq!(body_json(&marked)["markedRead"], true);
        let _ = read_raw_with_backend(&backend, &acct, "uid:7:3", "tok", true);
        assert_eq!(ops.downloads(), 1);
        assert_eq!(ops.marks(), 1, "marked once, then the cache knows");
        // Another message in the same mailbox is its own fetch.
        let _ = read_raw_with_backend(&backend, &acct, "uid:7:4", "tok", false);
        assert_eq!(ops.downloads(), 2);
    }

    #[test]
    fn raw_read_refuses_a_caller_without_access_even_when_cached() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        let (name, path) = unique("raw-acl");
        let project_id = insert_project(&name, &path);
        let (name2, path2) = unique("raw-acl-other");
        let project2 = insert_project(&name2, &path2);
        let theirs = format!("theirs@{name2}.example");
        let acct = format!("acc-raw-{}", uuid::Uuid::new_v4().simple());
        seed_address(&project2, &theirs, "active", Some(&acct));
        // Put their message in the cache (as their own read would).
        let ops = std::sync::Arc::new(CountingImap::default());
        let (backend, handle) = counting_backend(ops.clone());
        let fill = raw_read::raw_reads().read(&raw_read::RawKey::new(&acct, "M1"), false, || {
            backend.fetch_raw_message(&handle, "M1", false)
        });
        assert!(fill.is_ok(), "{fill:?}");
        assert!(raw_read::raw_reads().cached().contains(&raw_read::RawKey::new(&acct, "M1")));

        let token = messages::encode_message_id(&theirs, "M1");
        let resp = handle_read(&params(&[("project", &path), ("id", &token), ("raw", "1")]));
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "not_found");
        assert!(body_json(&resp).get("rawBase64").is_none(), "{}", resp.body);

        cleanup_project(&project_id);
        cleanup_project(&project2);
    }

    #[test]
    fn raw_read_error_reaches_only_that_fetchs_waiters_and_is_never_cached() {
        let ops = std::sync::Arc::new(CountingImap::held());
        ops.failures.store(1, std::sync::atomic::Ordering::SeqCst);
        let (backend, acct) = counting_backend(ops.clone());
        let key = raw_read::RawKey::new(&acct, "uid:7:5");
        let reads = raw_read::raw_reads();
        std::thread::scope(|s| {
            let _release = ReleaseOnDrop(&ops);
            let first = s.spawn(|| read_raw_with_backend(&backend, &acct, "uid:7:5", "tok", false));
            wait_until("the first read to start its fetch", || reads.joiners(&key) == Some(0));
            let second = s.spawn(|| read_raw_with_backend(&backend, &acct, "uid:7:5", "tok", false));
            wait_until("the second read to join it", || reads.joiners(&key) == Some(1));
            ops.release();
            for r in [first.join().expect("first"), second.join().expect("second")] {
                assert_eq!(r.status, "502 Bad Gateway", "{}", r.body);
                assert_eq!(body_json(&r)["error"]["code"], "engine");
                assert!(r.body.contains("made-up IMAP failure"), "{}", r.body);
            }
        });
        assert_eq!(ops.downloads(), 1, "both waiters got the one fetch's error");
        assert!(!reads.cached().contains(&key), "an error is never cached");
        // The next read is a new fetch, and it succeeds: the error did not stick.
        let next = read_raw_with_backend(&backend, &acct, "uid:7:5", "tok", false);
        assert_eq!(raw_bytes(&next), RAW_TEST_MESSAGE);
        assert_eq!(ops.downloads(), 2, "the read after a failed fetch fetches again");
    }

    #[test]
    fn raw_read_revoked_access_is_refused_on_the_next_read_even_when_cached() {
        let _g = crate::mail::mail_server_test_lock();
        clear_mail_server();
        let (name, path) = unique("raw-rvk");
        let reader = insert_project(&name, &path);
        let (name2, path2) = unique("raw-rvk-own");
        let owner = insert_project(&name2, &path2);
        let shared = format!("shared@{name2}.example");
        let acct = format!("acc-rvk-{}", uuid::Uuid::new_v4().simple());
        seed_address(&owner, &shared, "active", Some(&acct));
        let inbox_id: String = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let id = conn
                .query_row(
                    "SELECT id FROM mail_addresses WHERE address = ?1",
                    rusqlite::params![shared],
                    |r| r.get(0),
                )
                .expect("seeded address id");
            conn.execute(
                "INSERT INTO mail_inbox_grants (source, inbox_id, project_id, level, created_at) \
                 VALUES ('hosted', ?1, ?2, 'read', 100)",
                rusqlite::params![id, reader],
            )
            .expect("grant read");
            id
        };
        // The message is cached (as an earlier read would leave it).
        let ops = std::sync::Arc::new(CountingImap::default());
        let (backend, handle) = counting_backend(ops.clone());
        let key = raw_read::RawKey::new(&acct, "M1");
        raw_read::raw_reads()
            .read(&key, false, || backend.fetch_raw_message(&handle, "M1", false))
            .expect("fill the cache");
        let token = messages::encode_message_id(&shared, "M1");
        let read = || handle_read(&params(&[("project", &path), ("id", &token), ("raw", "1")]));

        // With the grant the read gate passes (this test box has no mail
        // server, so the answer after the gate is 503, never not_found).
        let before = read();
        assert_eq!(before.status, "503 Service Unavailable", "{}", before.body);

        // Revoke, and the very next read is refused, cache or not.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "DELETE FROM mail_inbox_grants WHERE source = 'hosted' AND inbox_id = ?1 AND project_id = ?2",
                rusqlite::params![inbox_id, reader],
            )
            .expect("revoke");
        }
        assert!(raw_read::raw_reads().cached().contains(&key), "still cached");
        let after = read();
        assert_eq!(after.status, "404 Not Found", "{}", after.body);
        assert_eq!(body_json(&after)["error"]["code"], "not_found");
        assert!(body_json(&after).get("rawBase64").is_none(), "{}", after.body);

        cleanup_project(&reader);
        cleanup_project(&owner);
    }
}
