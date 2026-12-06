//! `/cli/mail/link/oauth/{start,status}` — the O4 OAuth LINK routes
//! (prd-email-oauth-providers-v1 §7). These begin an OAuth 2.0 link for a
//! Gmail (auth-code + loopback, §3b) or Microsoft 365 (device-code, §3a)
//! account and report progress — the daemon runs the whole flow
//! SERVER-SIDE; the CLI/UI only long-poll `status`.
//!
//! GATING: both routes are owner/Primary surface. `start` (POST) is
//! owner-or-admin-gated in the dispatcher (`is_owner_level_mutation`'s
//! `/cli/mail/link/oauth/` prefix); `status` (GET) has its own
//! owner-or-admin dispatcher clause (the `approvals/list` precedent). An
//! agent token never begins or observes a link.
//!
//! TOKENS + CODES NEVER LEAVE THE DAEMON. `start` returns only the
//! user-facing bits — Microsoft's `userCode`+`verificationUrl`, or (Gmail)
//! a "browser opened" acknowledgement. The `device_code`, the loopback
//! `code`, and every access/refresh token stay inside the daemon: the
//! server-side poll/exchange obtains them, `external::add_oauth_inbox`
//! VAULTS them (`ext-inbox-<id>-oauth`), and nothing here logs or returns
//! them (prd §7/§10, pre-mortem #9/#15).
//!
//! REMOTE-Gmail: Google's mail scope is not device-flow eligible, so Gmail
//! uses auth-code + loopback. When the desktop client is talking to a
//! **remote** daemon it passes `clientCapture: true` + a **client-local**
//! `redirectUri` (`http://127.0.0.1:<port>/cb`): the daemon does **not**
//! open a browser; the client opens the system browser on the user's
//! machine, captures the loopback code, and POSTs
//! `/cli/mail/link/oauth/complete`. When the client does not do that and
//! the daemon cannot open a system browser, `start` returns
//! `remote_unsupported` (teach, never hang). Microsoft (device flow) has
//! no such limit — it works local + remote without capture.
//!
//! No real network in this module's tests: the flow ENGINE ([`run_device_
//! flow`]/[`run_loopback_flow`]/[`serve_loopback`]) is injected with
//! O1's mock `HttpClient` + a real localhost loopback fed by a client
//! thread — no Google/Microsoft, no browser, ever.
//!
//! LOOPBACK HARDENING (M2): the 127.0.0.1 listener no longer trusts the
//! FIRST connection. It answers any callback whose `state` does not match
//! ours with a benign page and KEEPS listening, so a local attacker racing
//! `GET /cb?code=<their-code>&state=<stolen-state>` cannot abort or hijack
//! the link; only a state-valid callback proceeds, and PKCE (O1) then makes
//! even a state-valid injected code fail at the token exchange.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::cli_response::CliResponse;
use crate::mail::external::{self, ExtError};
use crate::mail::oauth::{
    self, CalAccess, ClientChoice, Features, FlowKind, HttpClient, OauthProvider, Poll, ReqwestHttp, Tokens,
};
use crate::mail::secrets::{FileSecretStore, SecretStore};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::cli_name;
#[cfg(target_os = "linux")]
use k2_core::product_name;

// ── MCS1: what a link does once its tokens arrive ───────────────────────

/// Where a completed link lands: a NEW row bound to a workspace, or an
/// in-place UPGRADE of an existing row (incremental re-consent).
#[derive(Debug, Clone)]
enum LinkTarget {
    New { project_id: String },
    Upgrade { row_id: String },
}

/// One link's plan, fixed at `start`: the provider, the client that will
/// mint the row (resolved ONCE so start/poll/exchange and the stamp agree),
/// the features consented for, the account it must be, and the target.
/// `Debug` is safe: [`ClientChoice`] redacts the Google secret.
#[derive(Debug, Clone)]
struct LinkPlan {
    provider: OauthProvider,
    client: ClientChoice,
    features: Features,
    address: String,
    target: LinkTarget,
    /// OA3 (0288): the person key of the login (or the owner token) that
    /// started a new link, recorded on the row when it lands. `None` for an
    /// agent's link and for upgrades (the row keeps what it has).
    linked_by: Option<String>,
    /// Calendar S1 (§3.9): who started the link, for its governance row
    /// (`actor`, `actor_role`), written when it lands on its own thread.
    audit_actor: Option<(String, String)>,
}

// ── Response helpers (the shared {code, hint} error contract) ───────────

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

fn ok_json(v: serde_json::Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

/// Resolve the caller's `workspace` to `(path, project_id)` — identity
/// from the resolved workspace, never trusted raw (mirrors
/// routes_external).
fn resolve_caller(project: &str) -> Result<(String, String), CliResponse> {
    let Some(path) = crate::workspace_msg::resolve_workspace(project) else {
        return Err(crate::workspace_routes::workspace_not_found_response(project));
    };
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
    };
    match project_id {
        Some(id) => Ok((path, id)),
        None => Err(error_response(
            "404 Not Found",
            "not_found",
            &format!("workspace not registered: {path}"),
        )),
    }
}

fn ext_error_hint(e: ExtError) -> String {
    match e {
        ExtError::Usage(h) | ExtError::NotFound(h) | ExtError::Exists(h) | ExtError::Engine(h) => h,
    }
}

// ── The pending-link registry (start records; the server-side flow task
// updates; status reads). In-memory + short-lived — a code/token NEVER
// lives here, only the terminal state + the connected address/hint. ─────

/// The state a link progresses through (prd §7 `status` contract).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkStatus {
    Pending,
    Connected,
    Denied,
    Expired,
    Error,
}

impl LinkStatus {
    fn as_str(self) -> &'static str {
        match self {
            LinkStatus::Pending => "pending",
            LinkStatus::Connected => "connected",
            LinkStatus::Denied => "denied",
            LinkStatus::Expired => "expired",
            LinkStatus::Error => "error",
        }
    }
}

/// One pending link's observable state. Carries NO secret — the address is
/// the account being linked (already known to the owner who started it).
/// `code` is the stable failure code (`account_mismatch`,
/// `admin_consent_required`, `device_code_blocked`, …) on an error.
#[derive(Debug, Clone)]
struct LinkEntry {
    status: LinkStatus,
    address: String,
    hint: Option<String>,
    code: Option<String>,
    admin_consent_url: Option<String>,
    upgrade: bool,
}

fn registry() -> &'static Mutex<HashMap<String, LinkEntry>> {
    static REG: OnceLock<Mutex<HashMap<String, LinkEntry>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
fn insert_pending(link_id: &str, address: &str) {
    insert_pending_plan(link_id, address, false);
}

fn insert_pending_plan(link_id: &str, address: &str, upgrade: bool) {
    registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(
            link_id.to_string(),
            LinkEntry {
                status: LinkStatus::Pending,
                address: address.to_string(),
                hint: None,
                code: None,
                admin_consent_url: None,
                upgrade,
            },
        );
}

// ── Client-capture secrets (remote Gmail) ───────────────────────────────
//
// When the K2 desktop app links Gmail against a remote daemon, the
// **client** binds 127.0.0.1 and captures Google's redirect; the daemon
// only holds PKCE verifier + state until `/complete` arrives. These
// secrets NEVER go on the status response.

struct ClientCapture {
    plan: LinkPlan,
    state: String,
    verifier: String,
    redirect_uri: String,
    expires_at: Instant,
}

fn capture_registry() -> &'static Mutex<HashMap<String, ClientCapture>> {
    static REG: OnceLock<Mutex<HashMap<String, ClientCapture>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Accept only loopback redirect URIs the desktop client may bind.
fn validate_client_redirect_uri(uri: &str) -> Result<(), String> {
    let uri = uri.trim();
    // http://127.0.0.1:<port>/cb  or  http://localhost:<port>/cb  (+ optional trailing path only /cb)
    let ok = (uri.starts_with("http://127.0.0.1:") || uri.starts_with("http://localhost:"))
        && uri.contains("/cb")
        && !uri.contains('@')
        && uri.len() < 128;
    if ok {
        Ok(())
    } else {
        Err(
            "redirectUri must be http://127.0.0.1:<port>/cb (client loopback only)"
                .to_string(),
        )
    }
}

fn set_terminal(link_id: &str, status: LinkStatus, hint: Option<String>) {
    let mut map = registry().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(e) = map.get_mut(link_id) {
        e.status = status;
        if hint.is_some() {
            e.hint = hint;
        }
    }
}

/// A failed link with a stable code (and, for `admin_consent_required`,
/// the URL a tenant admin opens). Never a token.
fn set_failure(link_id: &str, status: LinkStatus, code: &str, hint: String, admin_url: Option<String>) {
    let mut map = registry().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(e) = map.get_mut(link_id) {
        e.status = status;
        e.hint = Some(hint);
        e.code = Some(code.to_string());
        e.admin_consent_url = admin_url;
    }
}

/// A provider error during the flow → the teaching failure (PRD §3.2:
/// `admin_consent_required`, `device_code_blocked`, …).
fn fail_from_oauth(link_id: &str, plan: &LinkPlan, err: &oauth::OauthError) {
    let f = oauth::classify_link_error(plan.provider, err, &plan.client.id);
    set_failure(link_id, LinkStatus::Error, f.code, f.hint, f.admin_consent_url);
}

/// On a successful token acquisition (either flow):
///  1. the ACCOUNT CHECK (PRD §3.2) — the account that consented must be
///     the address being linked, else `account_mismatch` and nothing is
///     stored (an upgrade keeps its old bundle);
///  2. the scopes actually granted must cover mail when mail was asked
///     for (Google lets a person untick a scope), else `scope_not_granted`;
///  3. a NEW link mints the row + vaults the tokens
///     (`external::add_oauth_inbox`); an UPGRADE replaces the bundle in
///     place (`external::upgrade_oauth_inbox`), keeping id, grants, levels;
///  4. the row is stamped with features, granted scopes, the minting
///     client and the account's tenant/kind.
/// A row/vault failure flips the link to `error` with the reason (never a
/// token).
fn complete_with_tokens(
    secrets: &dyn SecretStore,
    http: &dyn HttpClient,
    plan: &LinkPlan,
    link_id: &str,
    tokens: &Tokens,
    now: i64,
) {
    let address = plan.address.as_str();
    let info = match oauth::check_account(plan.provider, tokens, address, http) {
        Ok(info) => info,
        Err(m) => {
            let who = m
                .signed_in
                .map(|s| format!("the sign-in was {s}"))
                .unwrap_or_else(|| "the provider did not say which account signed in".to_string());
            set_failure(
                link_id,
                LinkStatus::Error,
                "account_mismatch",
                format!(
                    "account mismatch: you are linking {address} but {who}. Nothing was stored \
                     — sign in as {address} (a private browser window helps) and link again"
                ),
                None,
            );
            return;
        }
    };
    // 0.46.17: Google always says which scopes it granted; a Google token
    // answer without them is taken as granting nothing (a link saved as
    // "connected" whose every IMAP login then failed was the field report).
    let granted = match tokens.scope.as_deref() {
        Some(s) => oauth::features_granted(plan.provider, s),
        None if plan.provider == OauthProvider::Gmail => Features { mail: false, calendar: CalAccess::None },
        None => plan.features,
    };
    if plan.features.mail && !granted.mail {
        let hint = if plan.provider == OauthProvider::Gmail {
            format!(
                "Google didn't grant mail access for {address}. Sign in again and tick the Gmail \
                 permission on Google's page. Nothing was stored"
            )
        } else {
            format!(
                "mail access was not granted for {address} — link again and allow {PRODUCT_NAME} to read \
                 and send mail. Nothing was stored"
            )
        };
        set_failure(link_id, LinkStatus::Error, "scope_not_granted", hint, None);
        return;
    }
    // A calendar-only link whose calendar scope was unticked would store
    // a row that can do nothing: refuse it the same way.
    if !plan.features.mail && plan.features.calendar.any() && !granted.calendar.any() {
        let what = match plan.features.calendar {
            CalAccess::Read => "see your calendar events",
            _ => "see and edit your calendar events",
        };
        set_failure(
            link_id,
            LinkStatus::Error,
            "scope_not_granted",
            format!(
                "calendar access was not granted for {address} — link again and allow {PRODUCT_NAME} to \
                 {what}. Nothing was stored"
            ),
            None,
        );
        return;
    }
    // What was asked AND granted: a read-only ask stays read-only even
    // when the provider hands back a wider scope (vs-live-2 CV-2).
    let features = Features {
        mail: plan.features.mail && granted.mail,
        calendar: plan.features.calendar.min(granted.calendar),
    };
    let meta = external::OauthMeta {
        features: features.as_db(),
        granted_scopes: tokens.scope.clone(),
        oauth_client: Some(plan.client.source.as_str().to_string()),
        oauth_client_hash: Some(plan.client.hash()),
        account_tenant: info.tenant.clone(),
        account_kind: info.kind.clone(),
        account_checked_at: Some(now),
    };
    let calendar_note = if plan.features.calendar.any() && !features.calendar.any() {
        concat!(" Calendar access was not granted — add it later with '", cli_name!(), " mail link upgrade'.")
    } else if features.calendar < plan.features.calendar {
        " Only read access to the calendar was granted."
    } else {
        ""
    };
    match &plan.target {
        LinkTarget::New { project_id } => {
            match external::add_oauth_inbox(secrets, project_id, plan.provider, address, tokens, &meta, now) {
                Ok(_) => {
                    if let Some(person) = plan.linked_by.as_deref() {
                        external::set_linked_by(address, person);
                    }
                    link_audit(plan, address, Some(project_id.as_str()), "link");
                    set_terminal(
                    link_id,
                    LinkStatus::Connected,
                    Some(if features.mail {
                        format!(
                            "connected {address} ({}) — agents in the bound workspace can read it \
                             and save drafts. {}{calendar_note}",
                            meta.features,
                            external::oauth_send_hint(plan.provider)
                        )
                    } else if features.calendar == CalAccess::Read {
                        format!(
                            "connected {address} (calendar, read-only) — agents in the bound \
                             workspace can read its primary calendar with '{CLI_NAME} cal events'; they \
                             can't change anything on it. Add shared calendars with '{CLI_NAME} cal \
                             calendars {address} --add <id|name>' (owner).{calendar_note}"
                        )
                    } else {
                        format!(
                            "connected {address} (calendar) — agents in the bound workspace can \
                             use its calendar with '{CLI_NAME} calendar' (drafts only: no attendees, \
                             nobody is emailed). Mail was not linked; add it later with '{CLI_NAME} mail \
                             link upgrade {address} --features mail'.{calendar_note}"
                        )
                    }),
                    );
                }
                Err(e) => set_terminal(link_id, LinkStatus::Error, Some(ext_error_hint(e))),
            }
        }
        LinkTarget::Upgrade { row_id } => {
            match external::upgrade_oauth_inbox(secrets, row_id, tokens, &meta, now) {
                Ok(_) => {
                    link_audit(plan, address, None, "link_upgrade");
                    set_terminal(
                        link_id,
                        LinkStatus::Connected,
                        Some(format!(
                            "upgraded {address} — now consented for {}; its grants, levels and ids \
                             are unchanged.{calendar_note}",
                            meta.features
                        )),
                    )
                }
                Err(e) => set_terminal(link_id, LinkStatus::Error, Some(ext_error_hint(e))),
            }
        }
    }
}

/// The governance row for a link that landed (§3.9), by who started it.
/// The link already happened on its own thread, so a failed write is
/// logged, never undone. Never the code, token or pasted address.
fn link_audit(plan: &LinkPlan, address: &str, workspace: Option<&str>, action: &str) {
    let Some(row) = external::inbox_for_address(address) else { return };
    let (actor, role) = plan.audit_actor.clone().unwrap_or_else(|| ("daemon".to_string(), "daemon".to_string()));
    if crate::mail::mailbox_guard::log_governance_as(
        &actor,
        &role,
        crate::mail::access::Source::Linked,
        &row.id,
        &row.email_address,
        workspace,
        action,
    )
    .is_err()
    {
        k2_core::log_debug!("[mail/link] the {action} audit row for a linked inbox could not be written");
    }
}

// ── Flow ENGINE (testable — O1 mock HttpClient, injected clock/sleep) ───

/// The server-side DEVICE-code poll loop (Microsoft, §3a): poll the token
/// endpoint every `interval` (honor `slow_down` with +5 s) until connected
/// / denied / expired, or the `device_code` lifetime elapses. On success it
/// creates the row + vaults tokens; every terminal outcome updates the
/// registry. The `device_code` is a PARAMETER, never returned or logged.
#[allow(clippy::too_many_arguments)]
fn run_device_flow(
    secrets: &dyn SecretStore,
    http: &dyn HttpClient,
    plan: &LinkPlan,
    link_id: &str,
    device_code: &str,
    interval_secs: i64,
    expires_in_secs: i64,
    now_fn: &mut dyn FnMut() -> i64,
    sleep_fn: &mut dyn FnMut(Duration),
) {
    let deadline = now_fn().saturating_add(expires_in_secs.max(0));
    let mut interval = interval_secs.max(1);
    loop {
        if now_fn() >= deadline {
            set_terminal(
                link_id,
                LinkStatus::Expired,
                Some(concat!("the device code expired before approval — run '", cli_name!(), " mail link add' again").to_string()),
            );
            return;
        }
        match oauth::device_poll(plan.provider, device_code, Some(&plan.client.id), http) {
            Ok(Poll::Ok(tokens)) => {
                complete_with_tokens(secrets, http, plan, link_id, &tokens, now_fn());
                return;
            }
            Ok(Poll::Pending) => {}
            Ok(Poll::SlowDown) => interval = interval.saturating_add(5),
            Ok(Poll::Denied) => {
                set_terminal(
                    link_id,
                    LinkStatus::Denied,
                    Some("access was denied in the browser".to_string()),
                );
                return;
            }
            Ok(Poll::Expired) => {
                set_terminal(
                    link_id,
                    LinkStatus::Expired,
                    Some(concat!("the device code expired before approval — run '", cli_name!(), " mail link add' again").to_string()),
                );
                return;
            }
            Err(e) => {
                fail_from_oauth(link_id, plan, &e);
                return;
            }
        }
        sleep_fn(Duration::from_secs(interval.max(1) as u64));
    }
}

/// What the loopback listener captured off the one redirect request.
struct LoopbackCapture {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// The server-side LOOPBACK flow (Gmail, §3b): await the state-VALID
/// redirect on the 127.0.0.1 listener (M2 — bad-state callbacks are ignored
/// and we keep listening; see [`serve_loopback`]), exchange the `code` for
/// tokens WITH the flow's PKCE `code_verifier` (M2), create the row + vault
/// them. Every terminal outcome updates the registry; the `code`/verifier/
/// tokens never leave the daemon.
#[allow(clippy::too_many_arguments)]
fn run_loopback_flow(
    secrets: &dyn SecretStore,
    http: &dyn HttpClient,
    plan: &LinkPlan,
    link_id: &str,
    listener: TcpListener,
    redirect_uri: &str,
    expected_state: &str,
    code_verifier: &str,
    timeout: Duration,
    now_fn: &mut dyn FnMut() -> i64,
) {
    // `serve_loopback` only returns a capture whose `state` matched ours —
    // it silently ignores (and keeps listening past) any wrong/missing-state
    // connection, so a local attacker's race can neither abort nor hijack
    // the link. A timeout means the real browser never returned in time.
    let capture = match serve_loopback(&listener, expected_state, timeout) {
        Ok(c) => c,
        Err(_) => {
            set_terminal(
                link_id,
                LinkStatus::Expired,
                Some(concat!("timed out waiting for the browser approval — run '", cli_name!(), " mail link add' again").to_string()),
            );
            return;
        }
    };
    if let Some(err) = capture.error {
        // Google redirects `?error=access_denied` on a refusal (with our
        // `state`, so it reaches us here rather than being ignored).
        let status = if err == "access_denied" { LinkStatus::Denied } else { LinkStatus::Error };
        set_terminal(link_id, status, Some(format!("the browser returned '{err}'")));
        return;
    }
    let Some(code) = capture.code else {
        set_terminal(
            link_id,
            LinkStatus::Error,
            Some("the redirect carried no authorization code".to_string()),
        );
        return;
    };
    // `None` client_secret override → the provider's placeholder resolves
    // (Google's Desktop secret; Microsoft omits it). Same seam as
    // `client_id_override`, currently `None`. `code_verifier` completes the
    // PKCE proof — an injected code minted in another session fails here.
    match oauth::loopback_exchange(
        plan.provider,
        &code,
        redirect_uri,
        code_verifier,
        Some(&plan.client.id),
        plan.client.secret.as_deref(),
        http,
    ) {
        Ok(tokens) => complete_with_tokens(secrets, http, plan, link_id, &tokens, now_fn()),
        Err(e) => fail_from_oauth(link_id, plan, &e),
    }
}

/// Write the tiny fixed HTTP text response the loopback always serves (the
/// browser tab that hit the redirect just shows this line). Carries no
/// secret and no per-request data — identical bytes for good and bad
/// callbacks so it leaks nothing.
fn write_loopback_page(stream: &mut std::net::TcpStream, page: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n{}Connection: close\r\n\r\n{}",
        page.len(),
        k2_core::frame_policy::CONNECT_HEADER_LINES,
        page
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

/// Await the loopback redirect, parsing `?code`/`?state`/`?error` from each
/// connection. Bounded by `timeout` (non-blocking accept loop) so a browser
/// that never returns can't hang the flow thread.
///
/// M2 — KEEP LISTENING PAST BAD STATE. A connection whose `state` does not
/// match `expected_state` (a local attacker racing the callback with a
/// stolen `state`+port, or any stray probe) is answered with a benign page
/// and IGNORED; the loop keeps accepting until a state-VALID callback
/// arrives or the deadline passes. Only a state-valid capture is returned —
/// so exactly one, the genuine browser redirect, ever reaches the exchange.
/// (An earlier design trusted the FIRST connection, which let an attacker
/// abort the link or inject a code; PKCE then closes the residual window.)
fn serve_loopback(
    listener: &TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<LoopbackCapture, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let mut data: Vec<u8> = Vec::new();
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            data.extend_from_slice(&buf[..n]);
                            // Stop at end-of-headers (the redirect is a bare
                            // GET) or a sane cap.
                            if data.windows(4).any(|w| w == b"\r\n\r\n") || data.len() > 16_384 {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let req = String::from_utf8_lossy(&data);
                let capture = parse_loopback_request(&req);
                // M2 CSRF/injection guard: only a state-VALID callback is
                // honored. Anything else (wrong/missing state — an attacker's
                // race or a stray probe) gets a benign page and is ignored;
                // we keep listening for the real one until the deadline.
                if oauth::validate_state(expected_state, capture.state.as_deref().unwrap_or(""))
                    .is_err()
                {
                    write_loopback_page(
                        &mut stream,
                        "This authorization request could not be matched. You can close this tab.",
                    );
                    if Instant::now() >= deadline {
                        return Err("loopback timeout".to_string());
                    }
                    continue;
                }
                write_loopback_page(
                    &mut stream,
                    "You can close this tab and return to your terminal.",
                );
                return Ok(capture);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err("loopback timeout".to_string());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Percent-decode a query value (`%XX`). `+` is left verbatim (auth codes
/// are percent-encoded, never form `+`-space; leaving it avoids corrupting
/// a code that legitimately contains one).
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse the loopback request's first line
/// (`GET /cb?code=…&state=… HTTP/1.1`) into a [`LoopbackCapture`].
fn parse_loopback_request(req: &str) -> LoopbackCapture {
    let mut cap = LoopbackCapture { code: None, state: None, error: None };
    let first = req.lines().next().unwrap_or("");
    let target = first.split_whitespace().nth(1).unwrap_or("");
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let val = percent_decode(v);
        let val = if val.is_empty() { None } else { Some(val) };
        match k {
            "code" => cap.code = val,
            "state" => cap.state = val,
            "error" => cap.error = val,
            _ => {}
        }
    }
    cap
}

// ── System-browser open (Gmail loopback; teach-not-hang when it can't) ──

/// Open `url` in the daemon machine's SYSTEM browser (never a webview —
/// Google rejects webviews, prd §2). A spawn failure (no opener / headless
/// / remote daemon) is the "remote_unsupported" signal the caller teaches.
///
/// Linux headless: `xdg-open` often **spawns successfully** with no
/// `DISPLAY` and does nothing visible — that used to return "browser
/// opened" while the user stared at an empty Settings card. Refuse when
/// there is no usable display so the desktop client must use clientCapture.
fn open_in_system_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let wayland = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        if display.trim().is_empty() && wayland.trim().is_empty() {
            return Err(
                concat!("no DISPLAY/WAYLAND_DISPLAY — this host is headless; use the ", product_name!(), " desktop \
                 app's client-capture Gmail flow (in-app browser)")
                    .into(),
            );
        }
    }
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(target_os = "macos"))]
    let opener = "xdg-open";
    k2_core::bg_proc::command(opener)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{opener}: {e}"))
}

// ── POST /cli/mail/link/oauth/start (owner) ─────────────────────────────

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct StartBody {
    address: String,
    provider: String,
    workspace: String,
    /// When true (desktop client on a **remote** daemon), the client binds
    /// loopback + opens the browser; the daemon only mints PKCE/state and
    /// waits for `POST …/complete`. Requires `redirect_uri`.
    client_capture: bool,
    /// Client-local `http://127.0.0.1:<port>/cb` (required with client_capture).
    redirect_uri: String,
    /// MCS1: what to consent for — `"mail"`, `"calendar"`, `"calendar-read"`,
    /// `"mail,calendar-read"` or a list of those words. Absent = mail.
    features: serde_json::Value,
    /// MCS1 incremental re-consent: an existing linked row (id or address)
    /// to upgrade IN PLACE. `features` then names what to add.
    inbox: String,
    /// GC-6: how long a client-capture link waits for `complete` (the
    /// headless paste-back asks 900). 0 = the default 300 s.
    capture_ttl_secs: u64,
    /// `k2 mail link relink` (0.46.17): with `inbox` and no `features`,
    /// re-consent in place for what the row already has (same row id,
    /// grants, levels and calendar features).
    relink: bool,
}

/// How long a client capture waits for `complete` by default, and at most
/// (prd-google-calendar-link-v1 §3.1: a person pasting back from a phone).
const DEFAULT_CAPTURE_TTL_SECS: u64 = 300;
const MAX_CAPTURE_TTL_SECS: u64 = 900;

/// `features` as a string or a list of strings.
fn parse_features(v: &serde_json::Value) -> Result<Option<Features>, String> {
    match v {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) => Features::parse(s),
        serde_json::Value::Array(items) => {
            let mut words = Vec::with_capacity(items.len());
            for i in items {
                words.push(
                    i.as_str()
                        .ok_or_else(|| "'features' must be a string or a list of strings".to_string())?
                        .to_string(),
                );
            }
            Features::parse(&words.join(","))
        }
        _ => Err("'features' must be a string or a list of strings".to_string()),
    }
}

/// A client id that is still the source placeholder can't link anything:
/// teach the owner to configure one instead of letting the provider answer
/// an opaque "app not found".
fn require_configured_client(provider: OauthProvider, client: &ClientChoice) -> Result<(), CliResponse> {
    if !oauth::is_placeholder_client_id(&client.id) {
        return Ok(());
    }
    let how = match provider {
        OauthProvider::Microsoft => {
            concat!("register an app in Microsoft Entra (any organisation directory + personal accounts, \
             'Allow public client flows' on, delegated Graph permissions openid profile email \
             offline_access User.Read Mail.ReadWrite Mail.Send Calendars.Read Calendars.ReadWrite), then run \
             '", cli_name!(), " mail oauth-config set --provider microsoft --client-id <application id> \
             [--tenant <tenant>]' or use Settings → Email Link → Sign-in apps")
        }
        OauthProvider::Gmail => {
            concat!("set your own Google OAuth Desktop client with '", cli_name!(), " mail oauth-config set --provider \
             gmail --client-id <id> --secret-stdin' or Settings → Email Link → Sign-in apps")
        }
    };
    Err(error_response(
        "409 Conflict",
        "not_configured",
        &format!("this {PRODUCT_NAME} build has no {} OAuth app configured — {how}", provider.as_str()),
    ))
}

/// POST `/cli/mail/link/oauth/start` — begin an OAuth link. Microsoft →
/// device-code (returns `userCode`+`verificationUrl`); Gmail → either
/// server-side loopback + system browser (local daemon) or **client
/// capture** (`clientCapture` + `redirectUri`: return `authorizationUrl`,
/// no browser on the daemon). A SERVER-SIDE task (or `/complete`) then
/// exchanges and vaults tokens. Codes/tokens are NEVER in the response.
pub fn handle_link_oauth_start(body: &[u8]) -> CliResponse {
    let b: StartBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => {
            return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}"))
        }
    };
    let requested = match parse_features(&b.features) {
        Ok(f) => f,
        Err(h) => return error_response("400 Bad Request", "usage", &h),
    };
    if !b.inbox.trim().is_empty() {
        return start_upgrade(&b, requested);
    }
    if b.relink {
        return error_response(
            "400 Bad Request",
            "usage",
            "a re-link needs 'inbox' — the linked inbox (id or address) to sign in again",
        );
    }
    let features = requested.unwrap_or(Features::MAIL);
    if b.address.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'address' — the account to link, e.g. you@gmail.com",
        );
    }
    if b.provider.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'provider' — 'gmail' or 'microsoft'",
        );
    }
    if b.workspace.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'workspace' — the ONE workspace this inbox binds to",
        );
    }
    let provider = match OauthProvider::from_str(b.provider.trim()) {
        Some(p) => p,
        None => {
            return error_response(
                "400 Bad Request",
                "usage",
                &format!(
                    "unknown provider '{}' — 'gmail' (IMAP-XOAUTH2) or 'microsoft' (Graph)",
                    b.provider.trim()
                ),
            )
        }
    };
    // MCS4 (PRD §3.2, Q3): a Google link may be calendar-only — no
    // restricted Gmail scope, so no CASA; Google sends invites itself.
    // prd-google-calendar-link-v1 §3.1 (GC-4): so may a Microsoft link;
    // mail verbs on such a row answer `scope_not_granted` (mail_scope_gate).
    if !features.mail && !features.calendar.any() {
        return error_response(
            "400 Bad Request",
            "usage",
            "a link needs mail or a calendar — use --features mail, calendar-read or \
             mail,calendar-read",
        );
    }
    let (_path, project_id) = match resolve_caller(&b.workspace) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // OA3 / a676bcf3: a login links its own account; an agent links for
    // the person its workspace acts for, if one is named.
    let linked_by = crate::mail::mailbox_guard::link_person(&project_id);
    let plan = LinkPlan {
        provider,
        client: oauth::resolve_client(provider),
        features,
        address: b.address.trim().to_string(),
        target: LinkTarget::New { project_id },
        linked_by,
        audit_actor: Some(crate::mail::mailbox_guard::governance_actor()),
    };
    start_plan(plan, b.client_capture, b.redirect_uri.trim(), b.capture_ttl_secs)
}

/// MCS1 `k2 mail link upgrade`: re-consent an EXISTING OAuth row for more
/// features. The row is found by id or address; its provider and address
/// are the row's own (a mismatching body value is a usage error); the new
/// consent asks for the union of what it has and what is asked.
fn start_upgrade(b: &StartBody, requested: Option<Features>) -> CliResponse {
    // `relink: true` (`k2 mail link relink`, 0.46.17) re-consents for what
    // the row already has when no features are named.
    if requested.is_none() && !b.relink {
        return error_response(
            "400 Bad Request",
            "usage",
            "an upgrade needs 'features' — what to add: mail, calendar-read (read-only) or \
             calendar (read and write)",
        );
    }
    let Some(row) = external::inbox_for_id_or_address(&b.inbox) else {
        return error_response(
            "404 Not Found",
            "not_found",
            &format!(
                "no linked inbox '{}' — '{CLI_NAME} mail link list' shows what's connected",
                b.inbox.trim()
            ),
        );
    };
    let fields = match external::read_oauth_fields(&row.id) {
        Ok(f) => f,
        Err(e) => return error_response("502 Bad Gateway", "engine", &e),
    };
    let provider = match fields.provider.as_deref().and_then(OauthProvider::from_str) {
        Some(p) if fields.auth_kind == external::AUTH_OAUTH => p,
        _ => {
            return error_response(
                "400 Bad Request",
                "usage",
                &format!(
                    "'{}' is linked with an app password, not OAuth — remove it ('{CLI_NAME} mail link \
                     remove') and link it again with --provider gmail|microsoft",
                    row.email_address
                ),
            )
        }
    };
    if !b.provider.trim().is_empty() && OauthProvider::from_str(b.provider.trim()) != Some(provider) {
        return error_response(
            "400 Bad Request",
            "usage",
            &format!("'{}' is a {} link", row.email_address, provider.as_str()),
        );
    }
    if !b.address.trim().is_empty() && !b.address.trim().eq_ignore_ascii_case(&row.email_address) {
        return error_response(
            "400 Bad Request",
            "usage",
            "'address' and 'inbox' name different accounts — pass just the inbox to upgrade",
        );
    }
    // A provider cool-down is the account's limit, not the token's: a new
    // sign-in won't lift it, so a re-link waits it out (0.46.17).
    if let Some(left) = crate::mail::imap_guard::cooldown_left(&row.id) {
        return crate::mail::imap_guard::rewrite_response(error_response(
            "502 Bad Gateway",
            "engine",
            &crate::mail::imap_guard::throttled_error(left),
        ));
    }
    let have = external::read_oauth_meta(&row.id)
        .and_then(|m| Features::parse(&m.features).ok().flatten())
        .unwrap_or(Features::MAIL);
    let add = requested.unwrap_or(have);
    // vs-live-2 CV-3: an upgrade only adds. Read-only on a link that can
    // write would be a silent no-op; going down means a new link.
    if add.calendar == CalAccess::Read && have.calendar == CalAccess::Write {
        return error_response(
            "400 Bad Request",
            "usage",
            &format!(
                "'{}' already has calendar write — to make it read-only, unlink it ('{CLI_NAME} mail \
                 link remove {}') and link it again with '{CLI_NAME} cal link'",
                row.email_address, row.email_address
            ),
        );
    }
    let plan = LinkPlan {
        provider,
        client: oauth::resolve_client(provider),
        features: have.union(add),
        address: row.email_address.clone(),
        target: LinkTarget::Upgrade { row_id: row.id.clone() },
        linked_by: None,
        audit_actor: Some(crate::mail::mailbox_guard::governance_actor()),
    };
    start_plan(plan, b.client_capture, b.redirect_uri.trim(), b.capture_ttl_secs)
}

/// Route a plan to its provider's flow. The request's shape is checked
/// first (a usage error teaches before anything else), then that a real
/// client is configured.
fn start_plan(plan: LinkPlan, client_capture: bool, redirect_uri: &str, capture_ttl_secs: u64) -> CliResponse {
    // GC-6: a paste-back (a person on a phone) may ask for up to 900 s;
    // only a client-capture link has a capture to keep.
    if capture_ttl_secs != 0 && (!client_capture || !(60..=MAX_CAPTURE_TTL_SECS).contains(&capture_ttl_secs)) {
        return error_response(
            "400 Bad Request",
            "usage",
            &format!(
                "captureTtlSecs is for clientCapture links only, from 60 to {MAX_CAPTURE_TTL_SECS} seconds"
            ),
        );
    }
    if client_capture && plan.provider.config().default_flow == FlowKind::DeviceCode {
        return error_response(
            "400 Bad Request",
            "usage",
            "clientCapture is only for Gmail loopback — Microsoft uses device flow",
        );
    }
    if client_capture {
        if redirect_uri.is_empty() {
            return error_response(
                "400 Bad Request",
                "usage",
                "clientCapture requires redirectUri (http://127.0.0.1:<port>/cb)",
            );
        }
        if let Err(h) = validate_client_redirect_uri(redirect_uri) {
            return error_response("400 Bad Request", "usage", &h);
        }
    }
    if let Err(resp) = require_configured_client(plan.provider, &plan.client) {
        return resp;
    }
    let link_id = uuid::Uuid::new_v4().to_string();
    match plan.provider.config().default_flow {
        FlowKind::DeviceCode => {
            if client_capture {
                return error_response(
                    "400 Bad Request",
                    "usage",
                    "clientCapture is only for Gmail loopback — Microsoft uses device flow",
                );
            }
            start_device(plan, &link_id)
        }
        FlowKind::Loopback if client_capture => {
            start_loopback_client_capture(plan, &link_id, redirect_uri, capture_ttl_secs)
        }
        FlowKind::Loopback => start_loopback(plan, &link_id),
    }
}

/// The loopback consent URL's extra params: `login_hint` always (the
/// account picker preselects the address being linked), and
/// `include_granted_scopes=true` on an upgrade (Google incremental auth).
fn loopback_extra(plan: &LinkPlan) -> Vec<(&'static str, String)> {
    let mut extra = vec![("login_hint", plan.address.clone())];
    if matches!(plan.target, LinkTarget::Upgrade { .. }) {
        extra.push(("include_granted_scopes", "true".to_string()));
    }
    extra
}

fn build_consent_url(
    plan: &LinkPlan,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
) -> Result<String, oauth::OauthError> {
    let extra = loopback_extra(plan);
    let extra_refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
    oauth::loopback_build_url_scoped(
        plan.provider,
        Some(&plan.client.id),
        redirect_uri,
        state,
        challenge,
        &oauth::scope_for(plan.provider, plan.features),
        &extra_refs,
    )
}

/// The common start answer fields (MCS1: features + upgrade).
fn plan_fields(plan: &LinkPlan, v: &mut serde_json::Value) {
    v["features"] = serde_json::json!(plan.features.as_db());
    v["upgrade"] = serde_json::json!(matches!(plan.target, LinkTarget::Upgrade { .. }));
    v["address"] = serde_json::json!(plan.address);
}

/// Microsoft device-code entry: `device_start` with the plan's scope set
/// and client, record the pending link, spawn the poll task, return the
/// user-facing code+URL (never the `device_code`).
fn start_device(plan: LinkPlan, link_id: &str) -> CliResponse {
    let http = ReqwestHttp::default();
    let scope = oauth::scope_for(plan.provider, plan.features);
    let device = match oauth::device_start_scoped(plan.provider, Some(&plan.client.id), &scope, &http)
    {
        Ok(d) => d,
        Err(e) => {
            let f = oauth::classify_link_error(plan.provider, &e, &plan.client.id);
            let code = if f.code == "oauth_error" { "engine" } else { f.code };
            let mut resp = error_response(
                "502 Bad Gateway",
                code,
                &format!("could not begin device authorization: {}", f.hint),
            );
            if let Some(url) = f.admin_consent_url {
                if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
                    v["error"]["adminConsentUrl"] = serde_json::json!(url);
                    resp.body = v.to_string();
                }
            }
            return resp;
        }
    };
    insert_pending_plan(link_id, &plan.address, matches!(plan.target, LinkTarget::Upgrade { .. }));
    let (lid, dc, interval, expires) = (
        link_id.to_string(),
        device.device_code.clone(),
        device.interval,
        device.expires_in,
    );
    let thread_plan = plan.clone();
    std::thread::spawn(move || {
        let secrets = FileSecretStore::default();
        let http = ReqwestHttp::default();
        let mut now_fn = || chrono::Utc::now().timestamp();
        let mut sleep_fn = |d: Duration| std::thread::sleep(d);
        run_device_flow(
            &secrets, &http, &thread_plan, &lid, &dc, interval, expires, &mut now_fn, &mut sleep_fn,
        );
    });
    let mut v = serde_json::json!({
        "ok": true,
        "flow": "device",
        "linkId": link_id,
        "userCode": device.user_code,
        "verificationUrl": device.verification_uri,
        "expiresIn": device.expires_in,
        "hint": format!(
            "go to {} and enter {} — sign in as {}",
            device.verification_uri, device.user_code, plan.address
        ),
    });
    plan_fields(&plan, &mut v);
    ok_json(v)
}

/// Gmail loopback entry: bind the 127.0.0.1 listener, build the consent
/// URL, OPEN the system browser (teach `remote_unsupported` if it can't),
/// record the pending link, spawn the await-and-exchange task, return the
/// "browser opened" acknowledgement.
fn start_loopback(plan: LinkPlan, link_id: &str) -> CliResponse {
    let (listener, addr) = match oauth::bind_ephemeral_loopback() {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                "502 Bad Gateway",
                "engine",
                &format!("could not bind a loopback listener: {e}"),
            )
        }
    };
    let redirect_uri = format!("http://{addr}/cb");
    let state = uuid::Uuid::new_v4().to_string();
    // PKCE (M2): a per-flow verifier/challenge pair. The challenge rides on
    // the (argv-visible) consent URL; the verifier stays in this flow's
    // in-memory state and is only revealed on the token exchange — so a
    // local attacker who scrapes `state`/`client_id` off the browser-launch
    // argv still cannot inject a code (they lack the verifier). It is
    // token-grade: never logged, redacted in `PkcePair`'s Debug.
    let pkce = match oauth::generate_pkce() {
        Ok(p) => p,
        Err(e) => {
            return error_response(
                "502 Bad Gateway",
                "engine",
                &format!("could not initialize the secure link: {e}"),
            )
        }
    };
    let url = match build_consent_url(&plan, &redirect_uri, &state, &pkce.challenge) {
        Ok(u) => u,
        Err(e) => {
            return error_response(
                "502 Bad Gateway",
                "engine",
                &format!("could not build the consent URL: {e}"),
            )
        }
    };
    if let Err(e) = open_in_system_browser(&url) {
        // Teach, never hang (prd §3b/§11.8): the listener drops here.
        return error_response(
            "409 Conflict",
            "remote_unsupported",
            &format!(
                "link Gmail on the machine running this {PRODUCT_NAME} daemon — its system browser handles \
                 Google's consent (a webview is refused, and a remote daemon can't reach your \
                 browser). The daemon could not open a browser: {e}"
            ),
        );
    }
    insert_pending_plan(link_id, &plan.address, matches!(plan.target, LinkTarget::Upgrade { .. }));
    // The PKCE verifier travels into the flow thread alongside `state` and
    // is consumed only by the token exchange — it never touches the
    // registry, a log line, or the response.
    let (lid, ruri, st, verifier) = (
        link_id.to_string(),
        redirect_uri.clone(),
        state.clone(),
        pkce.verifier.clone(),
    );
    let thread_plan = plan.clone();
    std::thread::spawn(move || {
        let secrets = FileSecretStore::default();
        let http = ReqwestHttp::default();
        let mut now_fn = || chrono::Utc::now().timestamp();
        run_loopback_flow(
            &secrets,
            &http,
            &thread_plan,
            &lid,
            listener,
            &ruri,
            &st,
            &verifier,
            Duration::from_secs(300),
            &mut now_fn,
        );
    });
    let mut v = serde_json::json!({
        "ok": true,
        "flow": "loopback",
        "linkId": link_id,
        "hint": "a browser window opened — approve access there; this terminal is waiting",
    });
    plan_fields(&plan, &mut v);
    ok_json(v)
}

/// Gmail remote path: client binds 127.0.0.1 and will open the browser.
/// Daemon holds PKCE verifier + state until `POST …/complete`. Never opens
/// a browser on the daemon host.
fn start_loopback_client_capture(plan: LinkPlan, link_id: &str, redirect_uri: &str, capture_ttl_secs: u64) -> CliResponse {
    if redirect_uri.is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "clientCapture requires redirectUri (http://127.0.0.1:<port>/cb)",
        );
    }
    if let Err(h) = validate_client_redirect_uri(redirect_uri) {
        return error_response("400 Bad Request", "usage", &h);
    }
    let state = uuid::Uuid::new_v4().to_string();
    let pkce = match oauth::generate_pkce() {
        Ok(p) => p,
        Err(e) => {
            return error_response(
                "502 Bad Gateway",
                "engine",
                &format!("could not initialize the secure link: {e}"),
            )
        }
    };
    let url = match build_consent_url(&plan, redirect_uri, &state, &pkce.challenge) {
        Ok(u) => u,
        Err(e) => {
            return error_response(
                "502 Bad Gateway",
                "engine",
                &format!("could not build the consent URL: {e}"),
            )
        }
    };
    insert_pending_plan(link_id, &plan.address, matches!(plan.target, LinkTarget::Upgrade { .. }));
    {
        let mut map = capture_registry().lock().unwrap_or_else(|p| p.into_inner());
        // Drop expired captures so a long-lived daemon does not accumulate.
        let now = Instant::now();
        map.retain(|_, c| c.expires_at > now);
        map.insert(
            link_id.to_string(),
            ClientCapture {
                plan: plan.clone(),
                state: state.clone(),
                verifier: pkce.verifier.clone(),
                redirect_uri: redirect_uri.to_string(),
                expires_at: Instant::now()
                    + Duration::from_secs(if capture_ttl_secs == 0 { DEFAULT_CAPTURE_TTL_SECS } else { capture_ttl_secs }),
            },
        );
    }
    // authorizationUrl is public (state + challenge only). Verifier stays here.
    let mut v = serde_json::json!({
        "ok": true,
        "flow": "loopback",
        "linkId": link_id,
        "authorizationUrl": url,
        "state": state,
        "clientCapture": true,
        "hint": "open the authorization URL in a browser on this machine; the app captures the redirect",
    });
    plan_fields(&plan, &mut v);
    ok_json(v)
}

// ── POST /cli/mail/link/oauth/complete (owner; client-capture only) ─────

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct CompleteBody {
    link_id: String,
    /// Authorization code from Google's redirect (empty if `error` set).
    code: String,
    /// Must match the `state` issued on start (CSRF).
    state: String,
    /// Provider error from the redirect (`access_denied`, etc.).
    error: String,
}

/// POST `/cli/mail/link/oauth/complete` — desktop client finished the
/// loopback capture. Body may carry `code`+`state` or `error`+`state`.
/// Daemon validates state against the capture registry, exchanges (PKCE),
/// vaults tokens. The code is single-use and never returned on status.
pub fn handle_link_oauth_complete(body: &[u8]) -> CliResponse {
    let b: CompleteBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => {
            return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}"))
        }
    };
    let link_id = b.link_id.trim();
    if link_id.is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'linkId' — the id returned by oauth/start",
        );
    }
    // Validate state BEFORE consuming the capture so a wrong-state probe
    // cannot burn a live linkId (owner still holds the real complete).
    let cap = {
        let mut map = capture_registry().lock().unwrap_or_else(|p| p.into_inner());
        let Some(existing) = map.get(link_id) else {
            return error_response(
                "404 Not Found",
                "not_found",
                "no client-capture link for this linkId — it may have expired; start again",
            );
        };
        if Instant::now() > existing.expires_at {
            map.remove(link_id);
            set_terminal(
                link_id,
                LinkStatus::Expired,
                Some(
                    "the link expired before the browser returned — try Connect Gmail again"
                        .into(),
                ),
            );
            return error_response(
                "410 Gone",
                "expired",
                "the link expired before the browser returned — try Connect Gmail again",
            );
        }
        if oauth::validate_state(&existing.state, b.state.trim()).is_err() {
            // Leave the capture in place for the real client complete.
            return error_response(
                "400 Bad Request",
                "usage",
                "state mismatch — start the Gmail link again",
            );
        }
        // State matched — consume once (no second exchange / replay).
        map.remove(link_id).expect("capture present after get")
    };
    if !b.error.trim().is_empty() {
        let err = b.error.trim();
        let status = if err == "access_denied" {
            LinkStatus::Denied
        } else {
            LinkStatus::Error
        };
        set_terminal(
            link_id,
            status,
            Some(format!("the browser returned '{err}'")),
        );
        return ok_json(serde_json::json!({
            "ok": true,
            "state": status.as_str(),
            "linkId": link_id,
        }));
    }
    let code = b.code.trim();
    if code.is_empty() {
        set_terminal(
            link_id,
            LinkStatus::Error,
            Some("the redirect carried no authorization code".into()),
        );
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'code' (or set 'error' if the user denied access)",
        );
    }
    // Exchange on a worker path (caller is already spawn_blocking in the
    // mail POST arm). Verifier never leaves this process.
    let secrets = FileSecretStore::default();
    let http = ReqwestHttp::default();
    let now = chrono::Utc::now().timestamp();
    match oauth::loopback_exchange(
        cap.plan.provider,
        code,
        &cap.redirect_uri,
        &cap.verifier,
        Some(&cap.plan.client.id),
        cap.plan.client.secret.as_deref(),
        &http,
    ) {
        Ok(tokens) => {
            complete_with_tokens(&secrets, &http, &cap.plan, link_id, &tokens, now);
            let map = registry().lock().unwrap_or_else(|p| p.into_inner());
            let entry = map.get(link_id).cloned();
            let mut v = serde_json::json!({
                "ok": true,
                "state": entry.as_ref().map(|e| e.status.as_str()).unwrap_or("connected"),
                "linkId": link_id,
                "address": cap.plan.address,
            });
            if let Some(e) = entry {
                if let Some(code) = e.code {
                    v["code"] = serde_json::json!(code);
                }
                if let Some(h) = e.hint {
                    v["hint"] = serde_json::json!(h);
                }
            }
            ok_json(v)
        }
        Err(e) => {
            fail_from_oauth(link_id, &cap.plan, &e);
            error_response(
                "502 Bad Gateway",
                "engine",
                &format!("token exchange failed: {e}"),
            )
        }
    }
}

// ── GET /cli/mail/link/oauth/status (owner) ─────────────────────────────

/// GET `/cli/mail/link/oauth/status?linkId=…` — the long-poll target:
/// `{state: pending|connected|denied|expired|error, address?, hint?}`.
/// Never a token. An unknown/expired-from-memory linkId is a masked
/// not_found.
pub fn handle_link_oauth_status(params: &HashMap<String, String>) -> CliResponse {
    let Some(link_id) = params.get("linkId").map(String::as_str).filter(|s| !s.is_empty()) else {
        return error_response(
            "400 Bad Request",
            "usage",
            concat!("missing 'linkId' — the id returned by '", cli_name!(), " mail link add --provider …'"),
        );
    };
    let map = registry().lock().unwrap_or_else(|p| p.into_inner());
    match map.get(link_id) {
        Some(e) => {
            let mut body = serde_json::json!({
                "ok": true,
                "state": e.status.as_str(),
                "address": e.address,
                "upgrade": e.upgrade,
            });
            if let Some(h) = &e.hint {
                body["hint"] = serde_json::json!(h);
            }
            if let Some(c) = &e.code {
                body["code"] = serde_json::json!(c);
            }
            if let Some(u) = &e.admin_consent_url {
                body["adminConsentUrl"] = serde_json::json!(u);
            }
            ok_json(body)
        }
        None => error_response(
            "404 Not Found",
            "not_found",
            concat!("no such link — it may have completed and expired from memory; \
             run '", cli_name!(), " mail link add --provider …' again"),
        ),
    }
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — O1 mock HttpClient + an in-memory vault + a real
// localhost loopback fed by a client thread. NO Google/Microsoft, NO
// browser, NO tokens on the wire (house rules / prd §11.16).
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::net::TcpStream;
    use std::sync::Mutex as StdMutex;
    use k2_core::brand::CLI_NAME;

    // ── Fakes (mirror the O1 engine tests) ──

    /// Scripted HTTP mock: FIFO of canned `(status, body)`; an empty queue
    /// PANICS so a test that must not hit the network fails loudly. Records
    /// every request's form so tests can assert what went on the wire (e.g.
    /// the PKCE `code_verifier`).
    struct MockHttp {
        queue: StdMutex<VecDeque<(u16, String)>>,
        seen: StdMutex<Vec<Vec<(String, String)>>>,
    }
    impl MockHttp {
        fn new(replies: &[(u16, &str)]) -> Self {
            Self {
                queue: StdMutex::new(replies.iter().map(|(s, b)| (*s, b.to_string())).collect()),
                seen: StdMutex::new(Vec::new()),
            }
        }
        /// Value of a form field in the Nth recorded request.
        fn field(&self, n: usize, key: &str) -> Option<String> {
            self.seen.lock().unwrap().get(n).and_then(|form| {
                form.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
            })
        }
    }
    impl HttpClient for MockHttp {
        fn post_form(
            &self,
            _url: &str,
            form: &[(&str, &str)],
        ) -> Result<oauth::HttpResponse, oauth::OauthError> {
            self.seen
                .lock()
                .unwrap()
                .push(form.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
            let (status, body) = self
                .queue
                .lock()
                .unwrap()
                .pop_front()
                .expect("MockHttp: unexpected HTTP call (queue empty)");
            Ok(oauth::HttpResponse { status, body })
        }
    }

    #[derive(Default)]
    struct MemStore {
        map: StdMutex<HashMap<String, String>>,
    }
    impl SecretStore for MemStore {
        fn store(&self, _kind: &str, _secret: &str) -> Result<String, String> {
            Err("unused".into())
        }
        fn resolve(&self, k: &str) -> Result<Option<String>, String> {
            Ok(self.map.lock().unwrap().get(k).cloned())
        }
        fn delete(&self, k: &str) -> Result<(), String> {
            self.map.lock().unwrap().remove(k);
            Ok(())
        }
        fn store_exact(&self, k: &str, v: &str) -> Result<(), String> {
            self.map.lock().unwrap().insert(k.to_string(), v.to_string());
            Ok(())
        }
    }

    fn body_json(resp: &CliResponse) -> serde_json::Value {
        serde_json::from_str(&resp.body).expect("valid JSON body")
    }

    /// A fake unsigned id_token carrying `claims`.
    fn fake_id_token(claims: serde_json::Value) -> String {
        use base64::Engine as _;
        let b64 = |v: &serde_json::Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
        };
        format!("{}.{}.sig", b64(&serde_json::json!({"alg": "none"})), b64(&claims))
    }

    /// A token-endpoint success body with an id_token for `claims`.
    fn token_body(access: &str, refresh: &str, scope: &str, claims: serde_json::Value) -> String {
        serde_json::json!({
            "access_token": access,
            "refresh_token": refresh,
            "token_type": "Bearer",
            "expires_in": 3600,
            "scope": scope,
            "id_token": fake_id_token(claims),
        })
        .to_string()
    }

    /// A NEW-link plan with a fixed test client (BYO-shaped, so the stamp
    /// is checkable).
    fn plan_new(provider: OauthProvider, project: &str, address: &str, features: Features) -> LinkPlan {
        LinkPlan {
            provider,
            client: ClientChoice {
                id: "test-client-id".to_string(),
                secret: (provider == OauthProvider::Gmail).then(|| "test-secret".to_string()),
                source: oauth::ClientSource::Byo,
            },
            features,
            address: address.to_string(),
            target: LinkTarget::New { project_id: project.to_string() },
            linked_by: None,
            audit_actor: None,
        }
    }

    fn insert_project() -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, format!("loauth-{}", &id[..8]), format!("/tmp/loauth-{}", &id[..8])],
        )
        .expect("insert project");
        id
    }

    fn cleanup(project_id: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute(
            "DELETE FROM mail_external_inboxes WHERE owner_project_id = ?1",
            rusqlite::params![project_id],
        );
        let _ = conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![project_id]);
    }

    /// Read one row's oauth columns straight from the DB.
    fn row_oauth(address: &str) -> Option<(String, String, Option<String>, Option<i64>)> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT kind, auth_kind, provider, token_expires_at FROM mail_external_inboxes \
             WHERE email_address = ?1",
            rusqlite::params![address],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok()
    }

    // ── start/status route validation (no network) ──

    #[test]
    fn start_validates_before_any_flow() {
        assert_eq!(handle_link_oauth_start(b"not json").status, "400 Bad Request");
        for (b, needle) in [
            (r#"{}"#, "address"),
            (r#"{"address":"a@b.example"}"#, "provider"),
            (r#"{"address":"a@b.example","provider":"gmail"}"#, "workspace"),
        ] {
            let resp = handle_link_oauth_start(b.as_bytes());
            assert_eq!(resp.status, "400 Bad Request", "{b}");
            assert!(
                body_json(&resp)["error"]["hint"].as_str().unwrap().contains(needle),
                "{b}: {}",
                resp.body
            );
        }
        // Unknown provider teaches gmail|microsoft.
        let resp = handle_link_oauth_start(
            br#"{"address":"a@b.example","provider":"yahoo","workspace":"x"}"#,
        );
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"].as_str().unwrap().contains("gmail"));
        // Unknown workspace → shared 404 (a valid provider gets past the
        // provider gate, then fails workspace resolution BEFORE any dial).
        let resp = handle_link_oauth_start(
            br#"{"address":"a@b.example","provider":"microsoft","workspace":"no-such-ws-xyz"}"#,
        );
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
    }

    #[test]
    fn validate_client_redirect_uri_accepts_loopback_only() {
        assert!(validate_client_redirect_uri("http://127.0.0.1:54321/cb").is_ok());
        assert!(validate_client_redirect_uri("http://localhost:9/cb").is_ok());
        assert!(validate_client_redirect_uri("https://127.0.0.1:1/cb").is_err());
        assert!(validate_client_redirect_uri("http://evil.com/cb").is_err());
        assert!(validate_client_redirect_uri("http://127.0.0.1:1/other").is_err());
        assert!(validate_client_redirect_uri("http://user@127.0.0.1:1/cb").is_err());
    }

    #[test]
    fn client_capture_requires_redirect_and_rejects_microsoft() {
        let pid = insert_project();
        let ws = format!("/tmp/loauth-{}", &pid[..8]);
        // Microsoft + clientCapture → usage
        let body = serde_json::json!({
            "address": "a@b.example",
            "provider": "microsoft",
            "workspace": ws,
            "clientCapture": true,
            "redirectUri": "http://127.0.0.1:9/cb",
        });
        let resp = handle_link_oauth_start(body.to_string().as_bytes());
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(
            body_json(&resp)["error"]["hint"]
                .as_str()
                .unwrap()
                .contains("clientCapture"),
            "{}",
            resp.body
        );
        // Gmail clientCapture without redirectUri
        let body = serde_json::json!({
            "address": "a@b.example",
            "provider": "gmail",
            "workspace": ws,
            "clientCapture": true,
        });
        let resp = handle_link_oauth_start(body.to_string().as_bytes());
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(
            body_json(&resp)["error"]["hint"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains("redirect"),
            "{}",
            resp.body
        );
        cleanup(&pid);
    }

    #[test]
    fn client_capture_start_returns_authorization_url_without_browser() {
        // A configured (BYO) client: the REPLACE_ME placeholder is refused
        // with `not_configured` before any consent URL is built (MCS1).
        oauth::test_byo::clear();
        oauth::test_byo::set_client_id(OauthProvider::Gmail, "byo-gmail.apps.googleusercontent.com");
        let pid = insert_project();
        let ws = format!("/tmp/loauth-{}", &pid[..8]);
        let body = serde_json::json!({
            "address": "you@gmail.com",
            "provider": "gmail",
            "workspace": ws,
            "clientCapture": true,
            "redirectUri": "http://127.0.0.1:54321/cb",
        });
        let resp = handle_link_oauth_start(body.to_string().as_bytes());
        // If baked Gmail client is REPLACE_ME, loopback_build_url may still
        // succeed with a placeholder client id — we only require the shape.
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let j = body_json(&resp);
        assert_eq!(j["flow"], "loopback");
        assert_eq!(j["clientCapture"], true);
        assert!(j["linkId"].as_str().unwrap().len() > 8);
        assert!(j["authorizationUrl"].as_str().unwrap().starts_with("https://"));
        assert!(j["state"].as_str().unwrap().len() > 8);
        let lid = j["linkId"].as_str().unwrap().to_string();
        let st = j["state"].as_str().unwrap().to_string();
        // Wrong state → usage, capture still live
        let bad = serde_json::json!({
            "linkId": lid,
            "code": "fake",
            "state": "not-the-state",
        });
        let c = handle_link_oauth_complete(bad.to_string().as_bytes());
        assert_eq!(c.status, "400 Bad Request", "{}", c.body);
        // Real complete with access_denied terminates cleanly
        let denied = serde_json::json!({
            "linkId": lid,
            "state": st,
            "error": "access_denied",
        });
        let d = handle_link_oauth_complete(denied.to_string().as_bytes());
        assert_eq!(d.status, "200 OK", "{}", d.body);
        assert_eq!(body_json(&d)["state"], "denied");
        let params: HashMap<String, String> =
            HashMap::from([("linkId".to_string(), lid)]);
        assert_eq!(body_json(&handle_link_oauth_status(&params))["state"], "denied");
        cleanup(&pid);
    }

    #[test]
    fn complete_unknown_link_is_not_found() {
        let resp = handle_link_oauth_complete(
            br#"{"linkId":"ghost","code":"x","state":"y"}"#,
        );
        assert_eq!(resp.status, "404 Not Found");
        assert_eq!(body_json(&resp)["error"]["code"], "not_found");
    }

    #[test]
    fn status_requires_linkid_and_masks_unknown() {
        let resp = handle_link_oauth_status(&HashMap::new());
        assert_eq!(resp.status, "400 Bad Request");
        assert_eq!(body_json(&resp)["error"]["code"], "usage");
        let params: HashMap<String, String> =
            HashMap::from([("linkId".to_string(), "ghost-xyz".to_string())]);
        let resp = handle_link_oauth_status(&params);
        assert_eq!(resp.status, "404 Not Found");
        assert_eq!(body_json(&resp)["error"]["code"], "not_found");
    }

    // ── device flow: pending → success creates a graph row + vaults ──

    #[test]
    fn device_flow_creates_graph_row_and_vaults_tokens() {
        let project = insert_project();
        let address = format!("dev-{}@company.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);

        // authorization_pending (400) → then a success token body whose
        // id_token says the right account signed in (work tenant).
        let ok_body = token_body(
            "AT-secret",
            "RT-secret",
            &oauth::scope_for(OauthProvider::Microsoft, Features { mail: true, calendar: CalAccess::Write }),
            serde_json::json!({ "preferred_username": address, "tid": "tenant-guid-1" }),
        );
        let http = MockHttp::new(&[
            (400, r#"{"error":"authorization_pending"}"#),
            (200, ok_body.as_str()),
        ]);
        let store = MemStore::default();
        let mut clock = 1_000i64;
        let mut now_fn = || {
            clock += 1;
            clock
        };
        let mut sleep_fn = |_d: Duration| {};
        let plan = plan_new(
            OauthProvider::Microsoft,
            &project,
            &address,
            Features { mail: true, calendar: CalAccess::Write },
        );
        run_device_flow(
            &store,
            &http,
            &plan,
            &link_id,
            "DEVICE-CODE-secret",
            5,
            900,
            &mut now_fn,
            &mut sleep_fn,
        );
        // The poll carried the plan's client id (resolved once at start).
        assert_eq!(http.field(1, "client_id").as_deref(), Some("test-client-id"));

        // Registry flipped to connected.
        let params: HashMap<String, String> =
            HashMap::from([("linkId".to_string(), link_id.clone())]);
        let resp = handle_link_oauth_status(&params);
        assert_eq!(body_json(&resp)["state"], "connected", "{}", resp.body);

        // Row: kind=graph, auth_kind=oauth, provider=microsoft, expiry set.
        let (kind, auth_kind, provider, expiry) = row_oauth(&address).expect("row created");
        assert_eq!(kind, "graph");
        assert_eq!(auth_kind, "oauth");
        assert_eq!(provider.as_deref(), Some("microsoft"));
        assert!(expiry.unwrap() > 1_000, "token_expires_at set from now+expires_in");

        // Tokens are VAULTED under the oauth key — never a column/response.
        let id: String = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT id FROM mail_external_inboxes WHERE email_address = ?1",
                rusqlite::params![address],
                |r| r.get(0),
            )
            .unwrap()
        };
        let vaulted = store.resolve(&oauth::oauth_vault_key(&id)).unwrap().expect("vaulted");
        assert!(vaulted.contains("AT-secret") && vaulted.contains("RT-secret"));
        // The success response body carried NO token.
        assert!(!resp.body.contains("AT-secret") && !resp.body.contains("RT-secret"));
        // MCS1: the row is stamped with what was consented, the minting
        // client and the checked account (the id_token is never vaulted).
        let meta = external::read_oauth_meta(&id).expect("meta");
        assert_eq!(meta.features, "mail,calendar");
        assert_eq!(meta.oauth_client.as_deref(), Some("byo"));
        assert_eq!(meta.oauth_client_hash, Some(oauth::client_hash("test-client-id")));
        assert_eq!(meta.account_kind.as_deref(), Some("work"));
        assert_eq!(meta.account_tenant.as_deref(), Some("tenant-guid-1"));
        assert!(meta.account_checked_at.is_some());
        assert!(meta.granted_scopes.unwrap().contains("Mail.Send"));
        assert!(!vaulted.contains("id_token"), "the id_token is never vaulted");

        cleanup(&project);
    }

    #[test]
    fn device_flow_account_mismatch_stores_nothing() {
        let project = insert_project();
        let address = format!("typed-{}@company.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);
        let body = token_body(
            "AT-mm",
            "RT-mm",
            oauth::OauthProvider::Microsoft.config().scope,
            serde_json::json!({ "preferred_username": "someone-else@company.com", "tid": "t" }),
        );
        // The id_token doesn't match → the check asks /me, which this mock
        // refuses (default get_bearer) → mismatch.
        let http = MockHttp::new(&[(200, body.as_str())]);
        let store = MemStore::default();
        let plan = plan_new(OauthProvider::Microsoft, &project, &address, Features::MAIL);
        run_device_flow(
            &store, &http, &plan, &link_id, "DC", 5, 900, &mut || 1_000i64, &mut |_d: Duration| {},
        );
        let params = HashMap::from([("linkId".to_string(), link_id)]);
        let status = body_json(&handle_link_oauth_status(&params));
        assert_eq!(status["state"], "error");
        assert_eq!(status["code"], "account_mismatch");
        let hint = status["hint"].as_str().unwrap();
        assert!(hint.contains("someone-else@company.com") && hint.contains(&address), "{hint}");
        assert!(row_oauth(&address).is_none(), "nothing stored on a mismatch");
        assert!(store.map.lock().unwrap().is_empty(), "nothing vaulted on a mismatch");
        cleanup(&project);
    }

    #[test]
    fn device_flow_admin_consent_teaches_the_admin_url() {
        oauth::test_byo::clear();
        let project = insert_project();
        let address = format!("ac-{}@company.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);
        let http = MockHttp::new(&[(
            400,
            r#"{"error":"invalid_grant","error_description":"AADSTS65001: The user or administrator has not consented to use the application"}"#,
        )]);
        let store = MemStore::default();
        let plan = plan_new(OauthProvider::Microsoft, &project, &address, Features::MAIL);
        run_device_flow(
            &store, &http, &plan, &link_id, "DC", 5, 900, &mut || 1_000i64, &mut |_d: Duration| {},
        );
        let params = HashMap::from([("linkId".to_string(), link_id)]);
        let status = body_json(&handle_link_oauth_status(&params));
        assert_eq!(status["code"], "admin_consent_required");
        assert_eq!(
            status["adminConsentUrl"],
            "https://login.microsoftonline.com/organizations/adminconsent?client_id=test-client-id"
        );
        assert!(row_oauth(&address).is_none());
        cleanup(&project);
    }

    #[test]
    fn upgrade_replaces_the_bundle_in_place_and_keeps_the_row() {
        let project = insert_project();
        let address = format!("up-{}@company.com", &project[..8]);
        let store = MemStore::default();
        // A mail-only link first.
        let link_a = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_a, &address);
        let claims = serde_json::json!({ "preferred_username": address, "tid": "t-1" });
        let first = token_body(
            "AT-1",
            "RT-1",
            oauth::OauthProvider::Microsoft.config().scope,
            claims.clone(),
        );
        let plan = plan_new(OauthProvider::Microsoft, &project, &address, Features::MAIL);
        run_device_flow(
            &store,
            &MockHttp::new(&[(200, first.as_str())]),
            &plan,
            &link_a,
            "DC",
            5,
            900,
            &mut || 1_000i64,
            &mut |_d: Duration| {},
        );
        let row = external::inbox_for_address(&address).expect("row");
        // A grant on the row must survive the upgrade.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "UPDATE mail_external_inboxes SET primary_level = 'send' WHERE id = ?1",
                rusqlite::params![row.id],
            )
            .unwrap();
        }
        // A start for an upgrade with no features is a usage error.
        let resp = handle_link_oauth_start(
            serde_json::json!({ "inbox": address }).to_string().as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        // An upgrade signed in as someone else keeps the old bundle.
        let link_b = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_b, &address);
        let wrong = token_body(
            "AT-wrong",
            "RT-wrong",
            &oauth::scope_for(OauthProvider::Microsoft, Features { mail: true, calendar: CalAccess::Write }),
            serde_json::json!({ "preferred_username": "other@company.com", "tid": "t-1" }),
        );
        let up_plan = LinkPlan {
            target: LinkTarget::Upgrade { row_id: row.id.clone() },
            features: Features { mail: true, calendar: CalAccess::Write },
            ..plan.clone()
        };
        run_device_flow(
            &store,
            &MockHttp::new(&[(200, wrong.as_str())]),
            &up_plan,
            &link_b,
            "DC",
            5,
            900,
            &mut || 2_000i64,
            &mut |_d: Duration| {},
        );
        let kept = oauth::load_tokens(&store, &row.id).unwrap();
        assert_eq!(kept.access_token, "AT-1", "a failed upgrade keeps the old bundle");
        // The watcher had stopped on a refused sign-in; the re-consent
        // resumes it at once (0.46.17).
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT OR REPLACE INTO mail_watch_cursors (source, inbox_id, needs_relink, next_poll_at) VALUES ('linked', ?1, 1, 9999999999)",
                rusqlite::params![row.id],
            )
            .unwrap();
        }
        // The real upgrade: same row id, new bundle, calendar recorded.
        let link_c = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_c, &address);
        let good = token_body(
            "AT-2",
            "RT-2",
            &oauth::scope_for(OauthProvider::Microsoft, Features { mail: true, calendar: CalAccess::Write }),
            claims,
        );
        run_device_flow(
            &store,
            &MockHttp::new(&[(200, good.as_str())]),
            &up_plan,
            &link_c,
            "DC",
            5,
            900,
            &mut || 3_000i64,
            &mut |_d: Duration| {},
        );
        let params = HashMap::from([("linkId".to_string(), link_c)]);
        let status = body_json(&handle_link_oauth_status(&params));
        assert_eq!(status["state"], "connected", "{status}");
        assert_eq!(status["upgrade"], false, "insert_pending marks a plain link");
        let after = external::inbox_for_address(&address).expect("row");
        assert_eq!(after.id, row.id, "upgraded in place");
        assert_eq!(oauth::load_tokens(&store, &row.id).unwrap().access_token, "AT-2");
        assert_eq!(external::read_oauth_meta(&row.id).unwrap().features, "mail,calendar");
        let level: String = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT primary_level FROM mail_external_inboxes WHERE id = ?1",
                rusqlite::params![row.id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(level, "send", "levels survive the upgrade");
        let (marked, next): (i64, i64) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT needs_relink, next_poll_at FROM mail_watch_cursors WHERE source = 'linked' AND inbox_id = ?1",
                rusqlite::params![row.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!((marked, next), (0, 0), "the watcher resumes at once after a re-consent");
        cleanup(&project);
    }

    /// 0.46.17 field reports: (a) a person unticked the Gmail permission
    /// and the link saved as connected; (b) a reconnect left a workspace's
    /// sending on. A Gmail mail link without the Gmail scope, or with no
    /// scope list at all, is refused and nothing is stored; a good link
    /// lands at level draft and never touches the sending gate.
    #[test]
    fn gmail_without_the_gmail_permission_is_refused_and_links_never_turn_sending_on() {
        let project = insert_project();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE projects SET mail_agent_send = 'off' WHERE id = ?1", rusqlite::params![project])
                .expect("gate off");
        }
        for (tag, scope) in [("unticked", Some("openid https://www.googleapis.com/auth/userinfo.email")), ("noscope", None)] {
            let address = format!("pc-{tag}-{}@gmail.com", &project[..8]);
            let link_id = uuid::Uuid::new_v4().to_string();
            insert_pending(&link_id, &address);
            let tokens = Tokens {
                access_token: "GAT-secret".into(),
                refresh_token: Some("GRT-secret".into()),
                scope: scope.map(str::to_string),
                token_type: "Bearer".into(),
                expires_in: 3600,
                id_token: Some(fake_id_token(serde_json::json!({ "email": address, "email_verified": true }))),
            };
            let plan = plan_new(OauthProvider::Gmail, &project, &address, Features::MAIL);
            complete_with_tokens(&MemStore::default(), &MockHttp::new(&[]), &plan, &link_id, &tokens, 3_000);
            let st = body_json(&handle_link_oauth_status(&HashMap::from([("linkId".to_string(), link_id)])));
            assert_eq!(st["state"], "error", "{tag}: {st}");
            assert_eq!(st["code"], "scope_not_granted", "{tag}: {st}");
            assert!(st["hint"].as_str().expect("hint").contains("tick the Gmail permission"), "{st}");
            assert!(row_oauth(&address).is_none(), "{tag}: nothing stored");
        }
        let address = format!("pc-ok-{}@gmail.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);
        let tokens = Tokens {
            access_token: "GAT-secret".into(),
            refresh_token: Some("GRT-secret".into()),
            scope: Some(oauth::scope_for(OauthProvider::Gmail, Features::MAIL)),
            token_type: "Bearer".into(),
            expires_in: 3600,
            id_token: Some(fake_id_token(serde_json::json!({ "email": address, "email_verified": true }))),
        };
        let plan = plan_new(OauthProvider::Gmail, &project, &address, Features::MAIL);
        complete_with_tokens(&MemStore::default(), &MockHttp::new(&[]), &plan, &link_id, &tokens, 3_000);
        let st = body_json(&handle_link_oauth_status(&HashMap::from([("linkId".to_string(), link_id)])));
        assert_eq!(st["state"], "connected", "{st}");
        let (level, gate): (String, Option<String>) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let level = conn
                .query_row("SELECT primary_level FROM mail_external_inboxes WHERE email_address = ?1", rusqlite::params![address], |r| r.get(0))
                .expect("row");
            let gate = conn
                .query_row("SELECT mail_agent_send FROM projects WHERE id = ?1", rusqlite::params![project], |r| r.get(0))
                .expect("project");
            (level, gate)
        };
        assert_eq!(level, "draft", "a new link never starts at send");
        assert_eq!(gate.as_deref(), Some("off"), "linking never turns the sending gate on");
        cleanup(&project);
    }

    /// `relink: true` re-consents in place for what the row has; it needs
    /// an inbox, and a running provider cool-down refuses it (a new token
    /// doesn't lift the account's limit).
    #[test]
    fn relink_needs_an_inbox_and_waits_out_a_cooldown() {
        let resp = handle_link_oauth_start(serde_json::json!({ "relink": true }).to_string().as_bytes());
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let project = insert_project();
        let address = format!("rl-{}@gmail.com", &project[..8]);
        let row_id = uuid::Uuid::new_v4().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, host, port, username, created_at, \
                 auth_kind, provider, features) VALUES (?1, ?2, ?3, 'imap.gmail.com', 993, ?3, 100, 'oauth', 'gmail', 'mail,calendar')",
                rusqlite::params![row_id, project, address],
            )
            .expect("row");
        }
        assert!(crate::mail::imap_guard::note_failure(&row_id, "Too many simultaneous connections"));
        let resp = handle_link_oauth_start(serde_json::json!({ "inbox": address, "relink": true }).to_string().as_bytes());
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        let j = body_json(&resp);
        assert_eq!(j["error"]["code"], "inbox_throttled");
        assert!(j["error"]["retry_after_s"].as_u64().expect("retry") > 0);
        crate::mail::imap_guard::reset_for_test(&row_id);
        cleanup(&project);
    }

    #[test]
    fn start_refuses_a_placeholder_client_and_unknown_features() {
        oauth::test_byo::clear();
        let pid = insert_project();
        let ws = format!("/tmp/loauth-{}", &pid[..8]);
        // The placeholder check is pure (the baked id depends on the build
        // env, so it is driven with an explicit placeholder client).
        let placeholder = ClientChoice {
            id: "REPLACE_ME-microsoft-client-id".to_string(),
            secret: None,
            source: oauth::ClientSource::Baked,
        };
        let resp = require_configured_client(OauthProvider::Microsoft, &placeholder)
            .expect_err("a placeholder client is refused");
        assert_eq!(resp.status, "409 Conflict", "{}", resp.body);
        let real = ClientChoice { id: "6731de76-real".to_string(), ..placeholder.clone() };
        assert!(require_configured_client(OauthProvider::Microsoft, &real).is_ok());
        let j = body_json(&resp);
        assert_eq!(j["error"]["code"], "not_configured");
        assert!(j["error"]["hint"].as_str().unwrap().contains("oauth-config set --provider microsoft"));
        let bad = serde_json::json!({
            "address": "a@contoso.example", "provider": "microsoft", "workspace": ws,
            "features": "mail,contacts",
        });
        assert_eq!(handle_link_oauth_start(bad.to_string().as_bytes()).status, "400 Bad Request");
        cleanup(&pid);
    }

    /// One completed link (fake provider tokens, no network): the stored
    /// row's `features` and granted scopes.
    fn complete_link(provider: OauthProvider, features: Features, granted: &str, tag: &str) -> (String, serde_json::Value) {
        let project = insert_project();
        let domain = if provider == OauthProvider::Gmail { "gmail.com" } else { "contoso.example" };
        let address = format!("{tag}-{}@{domain}", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);
        let claims = if provider == OauthProvider::Gmail {
            serde_json::json!({ "email": address, "email_verified": true })
        } else {
            serde_json::json!({ "preferred_username": address, "tid": "tenant-guid-1" })
        };
        let tokens = Tokens {
            access_token: "AT-secret".into(),
            refresh_token: Some("RT-secret".into()),
            scope: Some(granted.to_string()),
            token_type: "Bearer".into(),
            expires_in: 3600,
            id_token: Some(fake_id_token(claims)),
        };
        let http = MockHttp::new(&[]);
        let store = MemStore::default();
        let plan = plan_new(provider, &project, &address, features);
        complete_with_tokens(&store, &http, &plan, &link_id, &tokens, 3_000);
        let params: HashMap<String, String> = HashMap::from([("linkId".to_string(), link_id)]);
        let st = body_json(&handle_link_oauth_status(&params));
        (address, st)
    }

    /// prd-google-calendar-link-v1 §3.1 (CV-2): a read-only calendar link
    /// is STORED `calendar-read` even when Google hands back an old write
    /// scope too (incremental auth), so the stored type keeps it read-only.
    #[test]
    fn calendar_read_link_is_stored_read_only_even_with_a_wider_grant() {
        let read_scopes = oauth::scope_for(OauthProvider::Gmail, Features::CALENDAR_READ);
        assert!(read_scopes.contains("calendar.events.readonly"), "{read_scopes}");
        assert!(read_scopes.contains("calendar.calendarlist.readonly"), "{read_scopes}");
        assert!(!read_scopes.contains("auth/calendar.events "), "no write scope asked: {read_scopes}");
        assert!(!read_scopes.contains("calendar.freebusy"), "{read_scopes}");
        assert!(!read_scopes.contains("mail.google.com"), "{read_scopes}");
        let wider = format!("{read_scopes} https://www.googleapis.com/auth/calendar.events");
        let (address, st) = complete_link(OauthProvider::Gmail, Features::CALENDAR_READ, &wider, "ro");
        assert_eq!(st["state"], "connected", "{st}");
        assert!(st["hint"].as_str().unwrap().contains("read-only"), "{st}");
        let row = external::inbox_for_address(&address).expect("row");
        let meta = external::read_oauth_meta(&row.id).expect("meta");
        assert_eq!(meta.features, "calendar-read");
        assert_eq!(
            oauth::calendar_level(OauthProvider::Gmail, &meta.features, meta.granted_scopes.as_deref().unwrap()),
            CalAccess::Read,
            "the stored type caps the wider grant"
        );
    }

    /// GC-4: a Microsoft link may be calendar-only now (`Calendars.Read`);
    /// the row has no mail, so mail verbs refuse with `scope_not_granted`.
    #[test]
    fn microsoft_calendar_only_read_link_stores_a_row_without_mail() {
        let scopes = oauth::scope_for(OauthProvider::Microsoft, Features::CALENDAR_READ);
        assert!(scopes.contains("Calendars.Read"), "{scopes}");
        assert!(!scopes.contains("Calendars.ReadWrite"), "{scopes}");
        assert!(!scopes.contains("Mail."), "{scopes}");
        let (address, st) = complete_link(OauthProvider::Microsoft, Features::CALENDAR_READ, &scopes, "msro");
        assert_eq!(st["state"], "connected", "{st}");
        let row = external::inbox_for_address(&address).expect("row");
        assert_eq!(row.kind, "graph");
        let meta = external::read_oauth_meta(&row.id).expect("meta");
        assert_eq!(meta.features, "calendar-read");
        assert!(!crate::mail::capabilities::linked_row_has_mail(&row.id));
        let r = crate::mail::capabilities::mail_scope_gate(&row, "mail.read").expect_err("no mail");
        assert!(r.body.contains("scope_not_granted"), "{}", r.body);
        // Unticked calendar consent on a calendar-only ask stores nothing.
        let (address, st) = complete_link(
            OauthProvider::Microsoft,
            Features::CALENDAR_READ,
            "openid profile email offline_access User.Read",
            "msnone",
        );
        assert_eq!(st["code"], "scope_not_granted", "{st}");
        assert!(st["hint"].as_str().unwrap().contains("see your calendar events"), "{st}");
        assert!(row_oauth(&address).is_none(), "nothing stored");
    }

    /// MCS4: a calendar-only Google link stores a row consented for
    /// `calendar` (no restricted Gmail scope asked or needed); one whose
    /// calendar scope was unticked stores nothing.
    #[test]
    fn calendar_only_google_link_stores_a_calendar_row_or_nothing() {
        let project = insert_project();
        let cal_only = Features { mail: false, calendar: CalAccess::Write };
        let scopes = oauth::scope_for(OauthProvider::Gmail, cal_only);
        assert!(!scopes.contains("mail.google.com"), "{scopes}");
        for (tag, granted, stored) in [
            ("ok", scopes.clone(), true),
            ("unticked", "openid https://www.googleapis.com/auth/userinfo.email".to_string(), false),
        ] {
            let address = format!("cal-{tag}-{}@gmail.com", &project[..8]);
            let link_id = uuid::Uuid::new_v4().to_string();
            insert_pending(&link_id, &address);
            let tokens = Tokens {
                access_token: "GAT-secret".into(),
                refresh_token: Some("GRT-secret".into()),
                scope: Some(granted),
                token_type: "Bearer".into(),
                expires_in: 3600,
                id_token: Some(fake_id_token(serde_json::json!({ "email": address, "email_verified": true }))),
            };
            let http = MockHttp::new(&[]);
            let store = MemStore::default();
            let plan = plan_new(OauthProvider::Gmail, &project, &address, cal_only);
            complete_with_tokens(&store, &http, &plan, &link_id, &tokens, 3_000);
            let params: HashMap<String, String> = HashMap::from([("linkId".to_string(), link_id)]);
            let st = body_json(&handle_link_oauth_status(&params));
            if stored {
                assert_eq!(st["state"], "connected", "{st}");
                assert!(st["hint"].as_str().unwrap().contains(&format!("{CLI_NAME} calendar")), "{st}");
                let row = external::inbox_for_address(&address).expect("row");
                let meta = external::read_oauth_meta(&row.id).expect("meta");
                assert_eq!(meta.features, "calendar");
                assert!(meta.granted_scopes.unwrap().contains("calendar.events"));
            } else {
                assert_eq!(st["state"], "error", "{st}");
                assert_eq!(st["code"], "scope_not_granted", "{st}");
                assert!(row_oauth(&address).is_none(), "nothing stored");
            }
        }
        cleanup(&project);
    }

    #[test]
    fn device_flow_denied_sets_denied_and_creates_no_row() {
        let project = insert_project();
        let address = format!("den-{}@company.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);
        let http = MockHttp::new(&[(400, r#"{"error":"access_denied"}"#)]);
        let store = MemStore::default();
        let mut now_fn = || 1_000i64;
        let mut sleep_fn = |_d: Duration| {};
        let plan = plan_new(OauthProvider::Microsoft, &project, &address, Features::MAIL);
        run_device_flow(
            &store,
            &http,
            &plan,
            &link_id,
            "DC",
            5,
            900,
            &mut now_fn,
            &mut sleep_fn,
        );
        let params: HashMap<String, String> =
            HashMap::from([("linkId".to_string(), link_id)]);
        assert_eq!(body_json(&handle_link_oauth_status(&params))["state"], "denied");
        assert!(row_oauth(&address).is_none(), "no row on denial");
        cleanup(&project);
    }

    // ── loopback flow: a client feeds ?code — row is an imap gmail row ──

    #[test]
    fn loopback_flow_captures_code_and_creates_gmail_imap_row() {
        let project = insert_project();
        let address = format!("lp-{}@gmail.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);

        let (listener, addr) = oauth::bind_ephemeral_loopback().expect("bind");
        let redirect_uri = format!("http://{addr}/cb");
        let state = "STATE-nonce".to_string();

        // A client thread plays the browser redirect: GET /cb?code=…&state=…
        let st = state.clone();
        let client = std::thread::spawn(move || {
            // Give the server loop a moment to arm its accept.
            std::thread::sleep(Duration::from_millis(50));
            let mut s = TcpStream::connect(addr).expect("connect loopback");
            let req = format!(
                "GET /cb?code=AUTH%2FCODE-secret&state={st} HTTP/1.1\r\nHost: localhost\r\n\r\n"
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            resp
        });

        // Token exchange reply (loopback_exchange POSTs the token endpoint).
        let reply = token_body(
            "GAT-secret",
            "GRT-secret",
            "https://mail.google.com/ openid https://www.googleapis.com/auth/userinfo.email",
            serde_json::json!({ "email": address, "email_verified": true }),
        );
        let http = MockHttp::new(&[(200, reply.as_str())]);
        let store = MemStore::default();
        let mut now_fn = || 2_000i64;
        let plan = plan_new(OauthProvider::Gmail, &project, &address, Features::MAIL);
        run_loopback_flow(
            &store,
            &http,
            &plan,
            &link_id,
            listener,
            &redirect_uri,
            &state,
            "PKCE-VERIFIER-abc",
            Duration::from_secs(5),
            &mut now_fn,
        );
        let served = client.join().unwrap();
        assert!(served.contains("close this tab"), "close-tab page served: {served}");

        // PKCE (M2): the flow's verifier round-tripped into the token POST,
        // with the plan's client id + secret (resolved once at start).
        assert_eq!(http.field(0, "code_verifier").as_deref(), Some("PKCE-VERIFIER-abc"));
        assert_eq!(http.field(0, "client_id").as_deref(), Some("test-client-id"));
        assert_eq!(http.field(0, "client_secret").as_deref(), Some("test-secret"));

        let params: HashMap<String, String> =
            HashMap::from([("linkId".to_string(), link_id)]);
        assert_eq!(body_json(&handle_link_oauth_status(&params))["state"], "connected");
        let (kind, auth_kind, provider, _e) = row_oauth(&address).expect("row");
        assert_eq!(kind, "imap");
        assert_eq!(auth_kind, "oauth");
        assert_eq!(provider.as_deref(), Some("gmail"));
        cleanup(&project);
    }

    // ── M2: a bad-state connection is IGNORED; the listener keeps listening
    // and the flow still completes on a subsequent good-state callback. ──

    #[test]
    fn loopback_bad_state_ignored_then_good_state_completes() {
        let project = insert_project();
        let address = format!("m2-{}@gmail.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);

        let (listener, addr) = oauth::bind_ephemeral_loopback().expect("bind");
        let redirect_uri = format!("http://{addr}/cb");
        let good_state = "GOOD-state".to_string();

        // The attacker connects FIRST with a stolen-but-wrong state + their
        // own code; then the real browser connects with the correct state.
        let gs = good_state.clone();
        let client = std::thread::spawn(move || {
            // 1) Attacker race: wrong state → must be ignored, NOT exchanged.
            std::thread::sleep(Duration::from_millis(50));
            let mut atk = TcpStream::connect(addr).expect("attacker connect");
            atk.write_all(
                b"GET /cb?code=ATTACKER-code&state=WRONG HTTP/1.1\r\nHost: localhost\r\n\r\n",
            )
            .unwrap();
            let mut atk_resp = String::new();
            let _ = atk.read_to_string(&mut atk_resp);

            // 2) Real browser: correct state + the genuine code.
            std::thread::sleep(Duration::from_millis(50));
            let mut real = TcpStream::connect(addr).expect("browser connect");
            let req = format!(
                "GET /cb?code=REAL-code&state={gs} HTTP/1.1\r\nHost: localhost\r\n\r\n"
            );
            real.write_all(req.as_bytes()).unwrap();
            let mut real_resp = String::new();
            let _ = real.read_to_string(&mut real_resp);
            (atk_resp, real_resp)
        });

        // Exactly ONE token-exchange reply is queued. If the attacker's
        // bad-state connection had reached the exchange, the genuine one
        // would panic on the empty queue — so a single reply PROVES only the
        // state-valid callback exchanged.
        let reply = token_body(
            "GAT",
            "GRT",
            "https://mail.google.com/",
            serde_json::json!({ "email": address }),
        );
        let http = MockHttp::new(&[(200, reply.as_str())]);
        let store = MemStore::default();
        let mut now_fn = || 4_000i64;
        let plan = plan_new(OauthProvider::Gmail, &project, &address, Features::MAIL);
        run_loopback_flow(
            &store,
            &http,
            &plan,
            &link_id,
            listener,
            &redirect_uri,
            &good_state,
            "PKCE-VERIFIER",
            Duration::from_secs(5),
            &mut now_fn,
        );
        let (atk_resp, real_resp) = client.join().unwrap();
        // Both connections got a benign page; only the good one closes-tab.
        assert!(atk_resp.contains("could not be matched"), "attacker page: {atk_resp}");
        assert!(real_resp.contains("close this tab"), "browser page: {real_resp}");

        // The exchange ran exactly once, for the REAL code (never the
        // attacker's), and it carried the flow's PKCE verifier.
        assert_eq!(http.field(0, "code").as_deref(), Some("REAL-code"));
        assert!(http.field(1, "code").is_none(), "only one exchange must run");
        assert_eq!(http.field(0, "code_verifier").as_deref(), Some("PKCE-VERIFIER"));

        let params: HashMap<String, String> =
            HashMap::from([("linkId".to_string(), link_id)]);
        assert_eq!(body_json(&handle_link_oauth_status(&params))["state"], "connected");
        assert!(row_oauth(&address).is_some(), "row created from the genuine callback");
        cleanup(&project);
    }

    #[test]
    fn loopback_wrong_state_only_times_out_no_row() {
        // A lone wrong-state connection is ignored; with no good callback the
        // flow times out (expired) and creates NO row — the attacker cannot
        // even force an early terminal state. Short timeout keeps it fast.
        let project = insert_project();
        let address = format!("m2to-{}@gmail.com", &project[..8]);
        let link_id = uuid::Uuid::new_v4().to_string();
        insert_pending(&link_id, &address);
        let (listener, addr) = oauth::bind_ephemeral_loopback().expect("bind");
        let redirect_uri = format!("http://{addr}/cb");
        let client = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(b"GET /cb?code=X&state=WRONG HTTP/1.1\r\n\r\n").unwrap();
            let mut r = String::new();
            let _ = s.read_to_string(&mut r);
            r
        });
        // Empty HTTP queue → a token exchange would PANIC (proves none ran).
        let http = MockHttp::new(&[]);
        let store = MemStore::default();
        let mut now_fn = || 3_000i64;
        let plan = plan_new(OauthProvider::Gmail, &project, &address, Features::MAIL);
        run_loopback_flow(
            &store,
            &http,
            &plan,
            &link_id,
            listener,
            &redirect_uri,
            "EXPECTED-state",
            "PKCE-VERIFIER",
            Duration::from_millis(400),
            &mut now_fn,
        );
        let atk_resp = client.join().unwrap();
        assert!(atk_resp.contains("could not be matched"), "attacker page: {atk_resp}");
        let params: HashMap<String, String> =
            HashMap::from([("linkId".to_string(), link_id)]);
        assert_eq!(body_json(&handle_link_oauth_status(&params))["state"], "expired");
        assert!(row_oauth(&address).is_none(), "no row when only a bad-state callback arrives");
        cleanup(&project);
    }

    // ── pure parsing ──

    #[test]
    fn parse_loopback_request_pulls_code_state_error() {
        let cap = parse_loopback_request("GET /cb?code=abc%2Fdef&state=xyz HTTP/1.1\r\n\r\n");
        assert_eq!(cap.code.as_deref(), Some("abc/def"));
        assert_eq!(cap.state.as_deref(), Some("xyz"));
        assert!(cap.error.is_none());

        let cap = parse_loopback_request("GET /cb?error=access_denied&state=xyz HTTP/1.1");
        assert_eq!(cap.error.as_deref(), Some("access_denied"));
        assert!(cap.code.is_none());
    }
}
