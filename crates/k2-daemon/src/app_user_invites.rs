//! App user invites and set-password links (prd-agent-app-users-v1 §5.4,
//! S4/S5).
//!
//! - `POST /cli/skin/users/invite` (owner, or an agent with "manage Apps"
//!   for its own workspace's Apps): mail a person a one-time link to set
//!   their own password, creating them App-only when they're new.
//! - `POST /cli/skin/users/reset-link` from an agent: [`handle_agent_reset`], the
//!   App's reset, mailed to the person, never returned to the agent.
//! - `POST /cli/skin/users/reset-link` from the owner: a reset link on K2's own
//!   page that, once used, drops the person's agent tie (`owner_reset`). Mailed to the
//!   stored email by default; `to` mails another address (which becomes
//!   their email on use); `code` hands the link to the owner instead.
//! - `POST /cli/skin/access/invites` (owner, or the App's own agent with
//!   "…manage them end to end"): the App's link lives (`inviteTtl`,
//!   `resetTtl`), its set-password page and its own subject and body.
//! - An App's forgot-password (`password.forgot` with its pass) mails a
//!   `reset` link the same way ([`forgot_by_pass`]); the pass never sees it.
//!
//! Mail goes through the box's own hosted mail (Stalwart) only, from the
//! address [`invite_sender`] picks, under the sending workspace's
//! governance for an agent or an App (off → refused, approval → held, the
//! link's clock starting when it leaves) and as the owner's own send for
//! the owner. No mail path: an agent is refused and never given a link;
//! the owner gets the link back once. No password ever goes in a mail.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use k2_core::skin::{self, app_login, invites};

use crate::cli_response::CliResponse;
use crate::mail::send::{self, DbOutboundStore, Gate, OutboundMessage, OutboundRequest, SendError, SendOutcome, SubmitBackend};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

/// An App's reset refused while the owner's reset is live (§5.4).
pub const OWNER_RESET_PENDING: &str = "owner_reset_pending";

pub const INVITE_ROUTE: &str = "/cli/skin/users/invite";
pub const RESET_LINK_ROUTE: &str = "/cli/skin/users/reset-link";
pub const SETTINGS_ROUTE: &str = "/cli/skin/access/invites";

// ── the hosted submit seam (tests: no real mail) ─────────────────────

type Backend = Arc<dyn SubmitBackend + Send + Sync>;

fn backend_slot() -> &'static Mutex<Option<Backend>> {
    static SLOT: std::sync::OnceLock<Mutex<Option<Backend>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Replace the hosted mail submit for this process (tests drive invites
/// end to end without a mail server; production never sets it). Also
/// used by the approvals queue for hosted mail when set.
pub fn set_backend_override(b: Option<Backend>) {
    *backend_slot().lock().unwrap_or_else(|e| e.into_inner()) = b;
}

/// The override, if a test set one.
pub fn backend_override() -> Option<Backend> {
    backend_slot().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// ── answers ──────────────────────────────────────────────────────────

fn refusal(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    }
}

fn method_not_allowed() -> CliResponse {
    refusal("405 Method Not Allowed", "method_not_allowed", "POST required")
}

fn usage(hint: &str) -> CliResponse {
    refusal("400 Bad Request", "usage", hint)
}

fn owner_only(hint: &str) -> CliResponse {
    refusal("403 Forbidden", "owner_only", hint)
}

fn send_error(e: SendError) -> CliResponse {
    match e {
        SendError::Usage(h) => refusal("400 Bad Request", "usage", &h),
        SendError::NotFound(h) => refusal("404 Not Found", "not_found", &h),
        SendError::Gated(h) => refusal("403 Forbidden", "gated", &h),
        SendError::SendMode(h) => refusal("409 Conflict", "send_mode", &h),
        SendError::Guardrail(h) => refusal("409 Conflict", "guardrail", &h),
        SendError::Conflict(h) => refusal("409 Conflict", "conflict", &h),
        SendError::RateLimited { window, hint } => CliResponse {
            status: "429 Too Many Requests",
            content_type: "application/json",
            body: json!({ "ok": false, "error": { "code": "rate_limited", "hint": hint, "window": window } }).to_string(),
        },
        SendError::Engine(h) => refusal("502 Bad Gateway", "engine", &h),
    }
}

pub const NO_MAIL_HINT: &str = concat!("Can't send the invite: this workspace has no address it can send from (", cli_name!(), " hostmail create). ", product_name!(), " never gives an invite link to an agent.");

fn gated_hint() -> String {
    concat!("can't send the invite: outbound email is off for this workspace. Your human can turn it on (", cli_name!(), " mail sending <ws> on) or send it themselves (", cli_name!(), " app user invite <u> --app <app>).").to_string()
}

fn no_page_hint(app_label: &str) -> String {
    format!(
        "{app_label} has no set-password page: set one with {CLI_NAME} app login settings {app_label} --set-password-url <url> (or turn on the box front door, whose /reset page works for every App)"
    )
}

fn json_body(body: &[u8]) -> Result<Value, CliResponse> {
    serde_json::from_slice::<Value>(body).ok().filter(Value::is_object).ok_or_else(|| usage("the body must be a JSON object"))
}

fn text<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty())
}

// ── who, from where ──────────────────────────────────────────────────

/// Who asked.
#[derive(Debug, Clone)]
pub enum By {
    /// The owner (owner token, Owner login, a K2 shell tab).
    Owner { actor: String },
    /// An agent of `ws` that passed the "manage Apps" gate.
    Agent { ws: String, actor: String },
    /// An App's platform pass (forgot), for workspace `ws`.
    App { ws: String, actor: String },
}

impl By {
    fn actor(&self) -> &str {
        match self {
            By::Owner { actor } | By::Agent { actor, .. } | By::App { actor, .. } => actor,
        }
    }
    fn is_owner(&self) -> bool {
        matches!(self, By::Owner { .. })
    }
}

/// Where a mail comes from.
#[derive(Debug, Clone)]
pub struct Sender {
    pub project_id: String,
    pub project_path: String,
    pub address: String,
    pub account_id: String,
    pub from_name: String,
    /// The governance this send runs under.
    pub gate: Gate,
    /// Email Notifications (E27): the notification sender this mail leaves
    /// from (the App's granted sender, or the system sender for an owner
    /// reset). `None`: a hosted mailbox, today's path.
    pub notify_sender: Option<String>,
}

fn project_path(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT path FROM projects WHERE id = ?1", rusqlite::params![project_id], |r| r.get::<_, String>(0)).ok()
}

/// The ONE place that decides who an invite or reset comes from (the
/// sender will most likely become the App's own domain on
/// the box's mail; that design is a follow-up, and changes only here).
///
/// Today: the box's hosted mail (Stalwart) only, never a linked inbox.
/// - An agent or an App: the sending workspace's one sendable hosted
///   address, under that workspace's governance. It can't pick another.
/// - The owner: `from` (a hosted address of the App's workspace), else
///   that workspace's address, sent as the owner's own (`Gate::On`).
///
/// `Ok(None)`: no address to send from. `Err`: a refusal to show.
///
/// Email Notifications (0.46.5, E27): with no `from`, an App whose email is
/// on sends its invites and resets from **its own granted sender** (a
/// notification sender no agent can read), under the same governance.
/// App-written text (the App's templates) never rides the system sender
/// (E14): only the App's own sender, else today's workspace address.
pub fn invite_sender(app: &str, app_ws: Option<&str>, by: &By, from: Option<&str>) -> Result<Option<Sender>, CliResponse> {
    if from.is_some() && !by.is_owner() {
        return Err(usage("an agent's invites come from its workspace's own address; only the owner picks another (from)"));
    }
    let Some(ws) = app_ws else {
        return Ok(None);
    };
    let Some(path) = project_path(ws) else { return Ok(None) };
    if from.is_none() {
        if let Some(s) = crate::email_notify::send::app_sender_if_on(app) {
            let gate = match by {
                By::Owner { .. } => Gate::On,
                _ => send::gate_for_path(&path).map_err(send_error)?,
            };
            return Ok(Some(Sender {
                project_id: ws.to_string(),
                project_path: path,
                address: s.address.clone(),
                account_id: String::new(),
                from_name: s.from_name.clone(),
                gate,
                notify_sender: Some(s.id),
            }));
        }
    }
    let address = match from {
        Some(addr) => match crate::mail::access::can_send(ws, addr) {
            Ok(inbox) if inbox.source == crate::mail::access::Source::Hosted => inbox,
            Ok(_) => return Err(usage("invites leave through this box's own mail (a hosted address), never a linked inbox")),
            Err(_) => return Err(usage(concat!("from must be a hosted address the App's workspace sends from (", cli_name!(), " mail inboxes)"))),
        },
        None => {
            let all = crate::mail::access::sendable_hosted(ws);
            match all.len() {
                0 => return Ok(None),
                1 => match crate::mail::access::can_send(ws, &all[0].0) {
                    Ok(i) => i,
                    Err(_) => return Ok(None),
                },
                n => {
                    return Err(refusal(
                        "409 Conflict",
                        "several_senders",
                        &format!(
                            "this workspace can send from {n} addresses; the owner picks one ({CLI_NAME} app user invite … --from <address>)"
                        ),
                    ))
                }
            }
        }
    };
    let Some(account_id) = address.account_id.clone() else { return Ok(None) };
    let gate = match by {
        By::Owner { .. } => Gate::On,
        _ => send::gate_for_path(&path).map_err(send_error)?,
    };
    let from_name = match by {
        By::Owner { .. } => box_label(),
        _ => k2_core::workspace::display::agent_display_name(&path),
    };
    Ok(Some(Sender { project_id: ws.to_string(), project_path: path, address: address.address, account_id, from_name, gate, notify_sender: None }))
}

/// K2's own set-password page on this box's front door
/// (`<front door>/cli/skin/password/set`): served by K2 from bundled bytes
/// (the daemon, or the gateway, never a skin root, a UI port or an App).
/// The host is [`k2_front_door_url`]'s: the stored front door, else the
/// box's own tunnel host, never a derived `skin.<sub>` host the relay may
/// not route. `Ok(None)` when the box has neither. Owner resets always
/// land here (security review 2026-10-25, item 1), and so does a
/// temporary password's `changeUrl` when the App has no page of its own.
///
/// `Err(why)`: the front door can't carry an owner reset (verification
/// review 2026-10-26, item 2): not `https://` (only exact
/// `http://localhost` / `http://127.0.0.1` may be plain), or its host is an
/// App's (a public domain or label an App answers on: the box's router
/// would hand `/cli/skin/password/set` to that App, whose agent reads it).
pub fn k2_set_password_page() -> Result<Option<String>, String> {
    k2_front_door_url(crate::skin_gateway::SET_PASSWORD_PATH)
}

/// Another of K2's own public pages, for a link K2 mails someone
/// (`<base><path>`): Email Notifications' confirm and stop pages
/// (`/cli/email/verify`, `/cli/email/stop`), which a mailbox forward's
/// confirm and every notice's stop link use too. Same rules as
/// [`k2_set_password_page`] (https or exact localhost, never an App's
/// host), but the base is a host that really reaches this daemon:
///
/// 1. the front door URL the owner STORED (Settings → Apps → front door,
///    `k2 app front-door … --url`), else
/// 2. the box's own tunnel URL `https://<sub>.k2.dev` (the primary tunnel
///    label always routes to the daemon), unless air-gap is on.
///
/// Never the derived `https://skin.<sub>.k2.dev`
/// ([`skin::effective_front_door`]): the relay routes that nested label
/// only after the Caddy front door registered it, so on most boxes it
/// answers 404 "Unknown subdomain" and a mailed link could never be used.
pub fn k2_front_door_url(path: &str) -> Result<Option<String>, String> {
    let stored = skin::get_front_door().ok().and_then(|d| d.url);
    let Some(base) = mail_link_base(stored.as_deref(), box_public_url().as_deref(), &app_hosts())? else {
        return Ok(None);
    };
    Ok(Some(format!("{base}{path}")))
}

/// The box's own tunnel URL (`https://<sub>.k2.dev`), when it has a tunnel
/// label and air-gap is off.
fn box_public_url() -> Option<String> {
    if k2_core::airgap::enabled() {
        return None;
    }
    k2_core::tunnel::config::load().ok().and_then(|c| c.public_url())
}

/// [`k2_front_door_url`]'s base: the stored front door, else the box's
/// tunnel URL, checked by [`front_door_base`]. `Ok(None)`: neither.
fn mail_link_base(stored: Option<&str>, box_url: Option<&str>, app_hosts: &[String]) -> Result<Option<String>, String> {
    let pick = |u: Option<&str>| u.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let Some(door) = pick(stored).or_else(|| pick(box_url)) else { return Ok(None) };
    front_door_base(&door, app_hosts).map(Some)
}

/// `door` without a trailing `/`, when K2's own pages may live on it:
/// https (or exact localhost) and not a host an App answers on (the box's
/// router would hand K2's page to that App, whose agent reads it).
fn front_door_base(door: &str, app_hosts: &[String]) -> Result<String, String> {
    let door = door.trim().trim_end_matches('/').to_string();
    let Some((_, host, _)) = invites::url_host(&door) else {
        return Err(format!("the front door ({door}) is not an http(s) URL"));
    };
    invites::check_set_password_url(&door, std::slice::from_ref(&host))
        .map_err(|_| format!("the front door ({door}) is not https:// (only http://localhost or http://127.0.0.1 may be plain)"))?;
    if app_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        return Err(format!("the front door's host {host} is an App's domain or label: that App would get {PRODUCT_NAME}'s own pages (set-password, email confirm)"));
    }
    Ok(door)
}

/// Every host an App (or a labelled service) answers on or could: each
/// published service's public origins (its label, the Meet bridge, custom
/// domains), its label host `<name>.<box>.k2.dev` whether exposed now or
/// not, and every nested label the tunnel routes away from the daemon.
fn app_hosts() -> Vec<String> {
    let services = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::published_services::list_all(&conn).unwrap_or_default()
    };
    let own = crate::apps::origins::box_names();
    let mut out = Vec::new();
    for svc in services {
        for o in crate::apps::origins::for_service(&svc.id, &svc.name) {
            if let Some((_, h, _)) = invites::url_host(&o) {
                out.push(h);
            }
        }
        out.extend(own.nested_all(&svc.name));
    }
    out.extend(k2_core::tunnel::subdomains::current().targets.keys().flat_map(|l| own.nested_all(l)));
    out
}

/// Can any workspace's agent read hosted mailbox `address` (its own, or a
/// mailbox shared with it)?
fn agent_readable(address: &str) -> bool {
    let ids: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = match conn.prepare("SELECT id FROM projects") {
            Ok(s) => s,
            Err(_) => return true,
        };
        let rows = st.query_map([], |r| r.get::<_, String>(0));
        match rows {
            Ok(r) => r.filter_map(Result::ok).collect(),
            Err(_) => return true,
        }
    };
    ids.iter().any(|id| crate::mail::access::can_read(id, address).is_ok())
}

/// The sender of an owner reset (security review 2026-10-25, item 2): a
/// hosted address of this box's mail that no workspace's agent can read
/// (a box/system mailbox), never a workspace mailbox; the mail's stored
/// copy is destroyed once the server takes it. `from`: the owner's pick;
/// none given → Email Notifications' sender for this App (its granted
/// sender when its email is on, else the box's system sender, E27, Q2:
/// both are senders no agent can read; an owner reset is K2's fixed text,
/// so it may ride the system sender). Neither → `Ok(None)` (the caller
/// asks for `from` or `code`).
pub fn owner_reset_sender(app: &str, from: Option<&str>) -> Result<Option<Sender>, CliResponse> {
    let Some(raw) = from.map(str::trim).filter(|s| !s.is_empty()) else {
        return match crate::email_notify::send::sender_for(Some(app)) {
            Ok(Some(s)) => Ok(Some(Sender {
                project_id: "box".to_string(),
                project_path: String::new(),
                address: s.address.clone(),
                account_id: String::new(),
                from_name: s.from_name.clone(),
                gate: Gate::On,
                notify_sender: Some(s.id),
            })),
            Ok(None) => Ok(None),
            Err(f) => Err(crate::email_notify::fail_response(&f)),
        };
    };
    let address = raw.to_ascii_lowercase();
    let row: Option<(Option<String>, Option<String>)> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT stalwart_account_id, owner_project_id FROM mail_addresses WHERE address = ?1 AND status = 'active'",
            rusqlite::params![address],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
    };
    let Some((Some(account_id), owner)) = row else {
        return Err(usage("from must be an active hosted address on this box's mail"));
    };
    if agent_readable(&address) {
        return Err(refusal(
            "409 Conflict",
            "sender_agent_readable",
            &format!("{address} is a mailbox an agent can read; a reset mailed from it could be taken. Use an address no agent reads, or --code to get the link yourself"),
        ));
    }
    Ok(Some(Sender {
        project_id: owner.unwrap_or_else(|| "box".to_string()),
        project_path: String::new(),
        address,
        account_id,
        from_name: box_label(),
        gate: Gate::On,
        notify_sender: None,
    }))
}

/// How the owner is named in a mail: the host of the stored front door,
/// else of the box's own tunnel URL (the host K2's mailed links use, see
/// [`k2_front_door_url`]; never a derived `skin.<sub>` host the relay may
/// not route), else "this K2 server".
pub(crate) fn box_label() -> String {
    skin::get_front_door()
        .ok()
        .and_then(|d| d.url)
        .filter(|u| !u.trim().is_empty())
        .or_else(box_public_url)
        .and_then(|u| u.split("://").nth(1).map(|h| h.split('/').next().unwrap_or(h).to_string()))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| concat!("this ", product_name!(), " server").to_string())
}

/// The App's set-password page (App invite and reset mails): its own
/// `setPasswordUrl`, else the STORED front door's `/reset`, else K2's own
/// set-password page on the box's own tunnel host (`https://<sub>.k2.dev`,
/// https and never an App's host, see [`k2_front_door_url`]), else none.
/// Never a derived `skin.<sub>` host: the relay routes that label only
/// once the Caddy front door registered it. The daemon itself serves no
/// `/reset`, so the box-host fallback is K2's page (same `#token`, same
/// `POST /cli/skin/password/reset`). The App's own page is checked again at
/// send time: it was on one of `app`'s hosts when it was set, but a custom domain
/// can lapse, and whoever holds that name next must not get the tokens.
pub fn set_password_page(app: &str, settings: &invites::InviteSettings) -> Option<String> {
    let stored = skin::get_front_door().ok().and_then(|d| d.url);
    let own = settings.set_password_url.as_deref().filter(|u| match invites::check_set_password_url(u, &page_hosts(app)) {
        Ok(_) => true,
        Err(_) => {
            k2_core::log_debug!("[skin] {app}: its set-password page isn't on one of its hosts any more; using {PRODUCT_NAME}'s");
            false
        }
    });
    app_set_password_page(own, stored.as_deref(), box_public_url().as_deref(), &app_hosts())
}

/// [`set_password_page`] on its inputs.
fn app_set_password_page(own: Option<&str>, stored: Option<&str>, box_url: Option<&str>, app_hosts: &[String]) -> Option<String> {
    if let Some(u) = own {
        return Some(u.to_string());
    }
    if let Some(door) = stored.map(str::trim).filter(|s| !s.is_empty()) {
        let door = door.trim_end_matches('/');
        return (door.starts_with("https://") || door.starts_with("http://")).then(|| format!("{door}/reset"));
    }
    mail_link_base(None, box_url, app_hosts).ok().flatten().map(|b| format!("{b}{}", crate::skin_gateway::SET_PASSWORD_PATH))
}

/// The App's name for mails (`host`: the box).
fn app_label(app: &str) -> String {
    if app == skin::HOST_APP_ID {
        return box_label();
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::published_services::get_by_id(&conn, app).ok().flatten().map(|s| s.name).unwrap_or_else(|| app.to_string())
}

/// `72 hours`, `3 days`, `15 minutes`.
pub fn ttl_words(secs: i64) -> String {
    let plural = |n: i64, w: &str| if n == 1 { format!("1 {w}") } else { format!("{n} {w}s") };
    if secs % 86_400 == 0 && secs >= 4 * 86_400 {
        plural(secs / 86_400, "day")
    } else if secs % 3600 == 0 {
        plural(secs / 3600, "hour")
    } else {
        plural((secs / 60).max(1), "minute")
    }
}

// ── one send ─────────────────────────────────────────────────────────

/// How a link reached the person.
#[derive(Debug)]
pub enum Delivered {
    /// The mail left; the link expires at this time.
    Sent { outbound_id: String, expires_at: i64 },
    /// The mail waits for the owner's approval; the clock starts when it leaves.
    Held { outbound_id: String },
}

struct Mail<'a> {
    purpose: &'a str,
    app: &'a str,
    to: &'a str,
    person: &'a skin::SkinPrincipal,
    page: &'a str,
    sender: &'a Sender,
    by: &'a By,
    settings: &'a invites::InviteSettings,
}

/// Compose and dispatch the mail carrying link `minted`. Any failure
/// drops the link (a mail that never left leaves nothing usable behind).
fn dispatch(m: &Mail<'_>, minted: &invites::Minted) -> Result<Delivered, CliResponse> {
    let fail = |r: CliResponse| {
        if let Err(e) = invites::remove(&minted.id) {
            k2_core::log_debug!("[invites] drop {} after a failed send: {e}", minted.id);
        }
        r
    };
    let app_name = app_label(m.app);
    let name = m.person.full_name.clone().unwrap_or_else(|| m.person.username.clone());
    let sender_label = match m.by {
        By::Owner { .. } => format!("the owner of {}", box_label()),
        By::Agent { .. } | By::App { .. } => format!("the {} agent", m.sender.from_name),
    };
    let expires = format!("{} after it was sent", ttl_words(minted.ttl_secs));
    let vars = invites::MailVars { app: &app_name, name: &name, username: &m.person.username, sender: &sender_label, expires: &expires };
    // An owner reset is K2's fixed text, never the App's template.
    let k2_text = invites::InviteTemplate::default();
    let tpl = match m.purpose {
        invites::PURPOSE_OWNER_RESET => &k2_text,
        invites::PURPOSE_INVITE => &m.settings.invite,
        _ => &m.settings.reset,
    };
    let composed = invites::compose(m.purpose, tpl, &vars, &invites::link_for(m.page, &minted.token));
    let to = match send::normalize_recipients(&[m.to.to_string()]) {
        Ok(t) => t,
        Err(e) => return Err(fail(send_error(e))),
    };
    // Email Notifications (E27): the App's granted sender, or for an owner
    // reset the system sender. One-time-link mails keep no copy anywhere
    // (the stored copy is destroyed, the log is metadata only).
    if let Some(sid) = m.sender.notify_sender.as_deref() {
        return dispatch_notify(m, minted, sid, &to[0], composed.subject, composed.body).map_err(fail);
    }
    let msg = OutboundMessage {
        from_name: Some(m.sender.from_name.clone()),
        from: m.sender.address.clone(),
        to,
        cc: Vec::new(),
        bcc: Vec::new(),
        policy_bcc: Vec::new(),
        reply_to: Vec::new(),
        subject: composed.subject,
        text_body: composed.body,
        in_reply_to: None,
        references: None,
        reply_source: None,
        attachments: Vec::new(),
        // One-time link: no stored copy stays in the sending mailbox.
        ephemeral: true,
        notify: None,
        forward_of: None,
        source_dmarc: None,
        source_check: None,
    };
    if let Err(e) = send::check_domain_send_mode(&crate::mail::secrets::FileSecretStore::default(), &m.sender.address) {
        return Err(fail(send_error(e)));
    }
    let engine_client;
    let override_backend = backend_override();
    let backend: Option<&dyn SubmitBackend> = match (m.sender.gate, &override_backend) {
        (Gate::On, Some(b)) => Some(&**b as &dyn SubmitBackend),
        (Gate::On, None) => match crate::mail::domains::engine_from_db() {
            Ok((client, _)) => {
                engine_client = client;
                Some(&engine_client)
            }
            Err(hint) => return Err(fail(refusal("503 Service Unavailable", "not_ready", &hint))),
        },
        _ => None,
    };
    let agent_name = match m.by {
        By::Owner { actor } => actor.clone(),
        _ => m.sender.from_name.clone(),
    };
    let req = OutboundRequest { project_id: &m.sender.project_id, agent_name: &agent_name, account_id: &m.sender.account_id, message: &msg, send_after: None };
    let store = DbOutboundStore::default();
    let now = k2_core::deploy::now();
    match send::gate_and_dispatch(&store, backend, m.sender.gate, &req, now) {
        Ok(SendOutcome::Submitted { id }) => match invites::activate(&minted.id) {
            Ok(Some(exp)) => Ok(Delivered::Sent { outbound_id: id, expires_at: exp }),
            Ok(None) => Err(CliResponse::internal_error("the link vanished while its mail was sent")),
            Err(e) => Err(CliResponse::internal_error(e)),
        },
        Ok(SendOutcome::Queued { id, .. }) => match invites::hold_for(&minted.id, &id) {
            Ok(()) => Ok(Delivered::Held { outbound_id: id }),
            Err(e) => Err(fail(CliResponse::internal_error(e))),
        },
        Ok(SendOutcome::Scheduled { .. }) => Err(fail(CliResponse::internal_error("an invite is never scheduled"))),
        Ok(SendOutcome::SubmitFailed { error, .. }) => Err(fail(refusal("502 Bad Gateway", "engine", &format!("the mail server didn't take the mail: {error}")))),
        Err(e) => Err(fail(send_error(e))),
    }
}

/// [`dispatch`] through Email Notifications (E27): an owner reset from the
/// system sender (K2's fixed text, the system budget), anything else from
/// the App's own sender under the sender's governance (approval holds it
/// in the approvals queue; the link's clock starts when it leaves).
fn dispatch_notify(m: &Mail<'_>, minted: &invites::Minted, sender_id: &str, to: &str, subject: String, body: String) -> Result<Delivered, CliResponse> {
    use crate::email_notify::{self as en, send as ens};
    let s = en::senders::find_live(sender_id).map_err(|f| en::fail_response(&f))?;
    let c = ens::Composed { subject, text: body, html: None };
    let app = (m.app != skin::HOST_APP_ID).then_some(m.app);
    let owner_reset = m.purpose == invites::PURPOSE_OWNER_RESET;
    let sent = if owner_reset || s.is_system() {
        // E14: only K2's fixed text rides the system sender.
        if s.is_system() && m.purpose != invites::PURPOSE_OWNER_RESET {
            return Err(refusal("409 Conflict", "system_sender", "an App's own invite text never leaves from the system sender"));
        }
        ens::system_send_from(&s, m.purpose, app, to, &c).map(Ok)
    } else {
        let actor = match m.by {
            By::Owner { actor } | By::Agent { actor, .. } | By::App { actor, .. } => actor.clone(),
        };
        ens::app_link_mail(&s, m.app, m.purpose, to, &c, m.sender.gate, &m.sender.project_id, &actor)
    };
    match sent {
        Ok(Ok(log_id)) => match invites::activate(&minted.id) {
            Ok(Some(exp)) => Ok(Delivered::Sent { outbound_id: log_id, expires_at: exp }),
            Ok(None) => Err(CliResponse::internal_error("the link vanished while its mail was sent")),
            Err(e) => Err(CliResponse::internal_error(e)),
        },
        Ok(Err(outbound_id)) => match invites::hold_for(&minted.id, &outbound_id) {
            Ok(()) => Ok(Delivered::Held { outbound_id }),
            Err(e) => Err(CliResponse::internal_error(e)),
        },
        Err(f) => Err(en::fail_response(&f)),
    }
}

/// The approvals queue sent a held mail: start the clock of the link it
/// carries (no-op for any other mail).
pub fn outbound_sent(outbound_id: &str) {
    match invites::activate_for_outbound(outbound_id) {
        Ok(Some(exp)) => k2_core::log_debug!("[invites] held mail {outbound_id} left; its link expires at {exp}"),
        Ok(None) => {}
        Err(e) => k2_core::log_debug!("[invites] activate for {outbound_id}: {e}"),
    }
}

fn audit(event: &str, actor: &str, line: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, actor, line, "-", "-", "cli"));
}

fn principal(username: &str) -> Result<Option<skin::SkinPrincipal>, CliResponse> {
    let Some(u) = skin::login_principal_username(username).map_err(CliResponse::internal_error)? else { return Ok(None) };
    skin::list_principals().map(|ps| ps.into_iter().find(|p| p.username == u)).map_err(CliResponse::internal_error)
}

fn holds_app(principal_id: &str, app: &str) -> Result<bool, CliResponse> {
    Ok(skin::list_grants()
        .map_err(CliResponse::internal_error)?
        .iter()
        .any(|g| g.subject_kind == "principal" && g.subject_id == principal_id && g.kind == "app" && g.target_id == app))
}

// ── POST /cli/skin/users/invite ──────────────────────────────────────

/// `POST /cli/skin/users/invite {username, app, email?, role?, from?}`.
/// `agent_ws`: the agent's workspace once the "manage Apps" gate passed.
pub fn handle_invite(body: &[u8], actor: &str, agent_ws: Option<&str>, is_post: bool) -> CliResponse {
    if !is_post {
        return method_not_allowed();
    }
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(username) = text(&v, &["username", "name"]) else { return usage("missing username") };
    let Some(raw_app) = text(&v, &["app", "appId"]) else { return usage(concat!("missing app: invites are for one App (", cli_name!(), " app user invite <u> --app <app>)")) };
    let by = match agent_ws {
        Some(ws) => By::Agent { ws: ws.to_string(), actor: actor.to_string() },
        None if crate::skin_routes::actor_is_agent(actor) => return owner_only("an agent invites through its workspace's \"manage Apps\" switch"),
        None => By::Owner { actor: actor.to_string() },
    };
    let app = match crate::skin_routes::resolve_app_target(raw_app) {
        Ok(a) => a,
        Err(e) => return usage(&e),
    };
    let app_ws = skin::ties::app_workspace(&app);
    if let By::Agent { ws, .. } = &by {
        if app == skin::HOST_APP_ID || app_ws.as_deref() != Some(ws.as_str()) {
            return owner_only(&format!("'{raw_app}' isn't an App of your workspace: only the owner invites people to it (ask your human)."));
        }
    }
    // The person: an existing one must be invitable by this caller and
    // have an email; a new one needs an email.
    let existing = match principal(username) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let email = match &existing {
        Some(p) => {
            if let By::Agent { ws, .. } = &by {
                let roles = match skin::list_roles() {
                    Ok(r) => r,
                    Err(e) => return CliResponse::internal_error(e),
                };
                let grants = match skin::list_grants() {
                    Ok(g) => g,
                    Err(e) => return CliResponse::internal_error(e),
                };
                let test_guest = skin::test_guests::get(&p.id).ok().flatten().is_some();
                let in_ws = crate::skin_routes::principal_in_workspace(p, &roles, &grants, ws);
                let on_app = grants.iter().any(|g| g.subject_kind == "principal" && g.subject_id == p.id && g.kind == "app" && g.target_id == app);
                // Only a person this workspace's agent added (security
                // review item 10): inviting the owner's people is the owner's.
                let its_own = skin::creators::workspace_of(&p.id).ok().flatten().as_deref() == Some(ws.as_str());
                // Never a box login (review 0.46.4).
                if crate::skin_routes::has_box_login(&p.id, &grants) {
                    return crate::skin_routes::box_login_refused(Some(ws.as_str()), &p.username);
                }
                if test_guest || !in_ws || !on_app || !its_own {
                    return owner_only(&format!(
                        "'{}' isn't your workspace's App user on that App: only the owner invites them (ask your human).",
                        p.username
                    ));
                }
            } else if !matches!(holds_app(&p.id, &app), Ok(true)) {
                return refusal("409 Conflict", "no_access", &format!("'{}' has no access to that App yet: add it first ({CLI_NAME} app user rooms {} --app {raw_app} …)", p.username, p.username));
            }
            match p.email.clone() {
                Some(e) => e,
                None => {
                    return refusal(
                        "409 Conflict",
                        "no_email",
                        &format!("'{}' has no email: set one with {CLI_NAME} app user email {} --email <e>, then invite.", p.username, p.username),
                    )
                }
            }
        }
        None => match text(&v, &["email"]) {
            Some(e) => match skin::normalize_email(e) {
                Ok(Some(e)) => e,
                _ => return usage("invalid email"),
            },
            None => return usage("an invite needs an email (the person is new)"),
        },
    };
    let settings = match invites::settings(&app) {
        Ok(s) => s,
        Err(e) => return CliResponse::internal_error(e),
    };
    let Some(page) = set_password_page(&app, &settings) else {
        return refusal("409 Conflict", "no_set_password_page", &no_page_hint(raw_app));
    };
    let sender = match invite_sender(&app, app_ws.as_deref(), &by, text(&v, &["from"])) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Some(s) = &sender {
        if s.gate == Gate::Off {
            return refusal("403 Forbidden", "gated", &gated_hint());
        }
    }
    if sender.is_none() && !by.is_owner() {
        return refusal("409 Conflict", "no_mail", NO_MAIL_HINT);
    }
    // Create a new person now (App-only; stamped and tied for an agent).
    let person = match existing {
        Some(p) => p,
        None => {
            let role = text(&v, &["role"]);
            if let By::Agent { ws, .. } = &by {
                // The same checks as an agent's plain add (§5.3).
                let add = json!({ "username": username, "app": app, "role": role, "email": email });
                let r = crate::skin_routes::handle_users_post_as(Some(ws), add.to_string().as_bytes(), actor);
                if !r.status.starts_with("200") {
                    return r;
                }
            } else {
                let created = if app == skin::HOST_APP_ID {
                    skin::add_principal_with_email(username, Some(&email))
                } else {
                    skin::add_principal_for_app(username, Some(&email), &app, role, actor)
                };
                if let Err(e) = created {
                    return usage(&e);
                }
            }
            match principal(username) {
                Ok(Some(p)) => p,
                Ok(None) => return CliResponse::internal_error("the new person vanished"),
                Err(r) => return r,
            }
        }
    };
    // Sending a link only starts things: nothing is tied for it. The person's
    // own password, set with it, releases any tie (a box login's ties instead:
    // `invites::consume`).
    let tie_on_use = app_ws.as_deref().map(|w| (w, skin::ties::REASON_INVITE));
    let minted = match invites::mint(&person.id, &app, invites::PURPOSE_INVITE, settings.invite_ttl_secs, sender.as_ref().map(|_| email.as_str()), false, tie_on_use, by.actor()) {
        Ok(m) => m,
        Err(invites::MintError::Throttled) => {
            return refusal("429 Too Many Requests", "throttled", "one invite per person a minute: wait, then send it again")
        }
        Err(invites::MintError::TiedElsewhere) => {
            return refusal(
                "409 Conflict",
                skin::ties::TIED_ELSEWHERE,
                &format!("{} is tied to another workspace's agent: that lifts when they choose their own password through that workspace's App, or with the owner's reset", person.username),
            )
        }
        Err(invites::MintError::OwnerResetPending) => return CliResponse::internal_error("an invite never waits for a reset"),
        Err(invites::MintError::Store(e)) => return CliResponse::internal_error(e),
    };
    let Some(sender) = sender else {
        // The owner with no mail path: the link, once.
        return returned_link(&minted, &page, &person, &app, by.actor(), "invite");
    };
    let mail = Mail { purpose: invites::PURPOSE_INVITE, app: &app, to: &email, person: &person, page: &page, sender: &sender, by: &by, settings: &settings };
    match dispatch(&mail, &minted) {
        Ok(d) => {
            audit("app_user_invite", by.actor(), &format!("{} app={app} to={email}", person.username));
            let r = delivered_json(d, &person, &app, &email, &sender, minted.ttl_secs, "Invite");
            // An agent hears what waits and which card clears it, as on an add.
            if matches!(by, By::Agent { .. }) {
                crate::skin_routes::with_waiting(r, body)
            } else {
                r
            }
        }
        Err(r) => r,
    }
}

fn delivered_json(d: Delivered, person: &skin::SkinPrincipal, app: &str, to: &str, sender: &Sender, ttl: i64, what: &str) -> CliResponse {
    let mut v = json!({
        "ok": true,
        "username": person.username,
        "app": app,
        "sentTo": to,
        "from": sender.address,
        "ttlSecs": ttl,
    });
    match d {
        Delivered::Sent { outbound_id, expires_at } => {
            v["delivered"] = json!("sent");
            v["outboundId"] = json!(outbound_id);
            v["expiresAt"] = json!(expires_at);
        }
        Delivered::Held { outbound_id } => {
            v["delivered"] = json!("held");
            v["outboundId"] = json!(outbound_id);
            v["expiresAt"] = Value::Null;
            v["hint"] = json!(format!(
                "{what} to {to} is waiting for your human's approval. The link's {} start when it's sent.",
                ttl_words(ttl)
            ));
        }
    }
    CliResponse::ok_json(v.to_string())
}

/// The owner's link, handed back once (no mail).
fn returned_link(minted: &invites::Minted, page: &str, person: &skin::SkinPrincipal, app: &str, actor: &str, what: &str) -> CliResponse {
    let exp = match invites::activate(&minted.id) {
        Ok(Some(e)) => e,
        Ok(None) => return CliResponse::internal_error("the link vanished"),
        Err(e) => return CliResponse::internal_error(e),
    };
    audit(&format!("app_user_{what}_link"), actor, &format!("{} app={app} returned to the owner", person.username));
    CliResponse::ok_json(
        json!({
            "ok": true,
            "username": person.username,
            "app": app,
            "delivered": "returned",
            "link": invites::link_for(page, &minted.token),
            "expiresAt": exp,
            "ttlSecs": minted.ttl_secs,
            "hint": "shown once: pass it to the person yourself (it works once)",
        })
        .to_string(),
    )
}

// ── POST /cli/skin/users/reset-link (owner) ──────────────────────────

/// `POST /cli/skin/users/reset-link {username, app?, to?, code?, from?}`
/// (the owner only). Using the link sets the password, ends every session
/// and drops the person's agent tie.
pub fn handle_reset_link(body: &[u8], actor: &str, is_post: bool) -> CliResponse {
    if !is_post {
        return method_not_allowed();
    }
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(username) = text(&v, &["username", "name"]) else { return usage("missing username") };
    // 0.46.6: an Admin resets App-only users, never a box login.
    let admin = match crate::skin_routes::owner_or_admin_for(actor, username) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let person = match principal(username) {
        Ok(Some(p)) => p,
        Ok(None) => return refusal("404 Not Found", "not_found", &format!("no App user {username:?}")),
        Err(r) => return r,
    };
    let grants = match skin::list_grants() {
        Ok(g) => g,
        Err(e) => return CliResponse::internal_error(e),
    };
    let mine: Vec<&skin::SkinGrant> = grants.iter().filter(|g| g.subject_kind == "principal" && g.subject_id == person.id && g.kind == "app").collect();
    let app = match text(&v, &["app", "appId"]) {
        Some(raw) => match crate::skin_routes::resolve_app_target(raw) {
            Ok(a) => a,
            Err(e) => return usage(&e),
        },
        // The tie's App first (the one the person keeps using), then any App
        // grant, then the box login.
        None => {
            let tie_ws = skin::ties::get(&person.id).ok().flatten().map(|t| t.workspace_id);
            let pick = mine
                .iter()
                .filter(|g| g.target_id != skin::HOST_APP_ID)
                .find(|g| tie_ws.is_some() && skin::ties::app_workspace(&g.target_id) == tie_ws)
                .or_else(|| mine.iter().find(|g| g.target_id != skin::HOST_APP_ID))
                .map(|g| g.target_id.clone());
            pick.unwrap_or_else(|| skin::HOST_APP_ID.to_string())
        }
    };
    if v.get("revoke").and_then(Value::as_bool) == Some(true) {
        // An Admin takes back the App's links, never the owner's live reset.
        return revoke_links(&person, &app, admin.is_none(), actor);
    }
    let code = v.get("code").and_then(Value::as_bool).unwrap_or(false);
    let to = match text(&v, &["to"]) {
        Some(raw) => match skin::normalize_email(raw) {
            Ok(Some(e)) => Some(e),
            _ => return usage("invalid to address"),
        },
        None => None,
    };
    if code && to.is_some() {
        return usage("pass to or code, not both");
    }
    let settings = match invites::settings(&app) {
        Ok(s) => s,
        Err(e) => return CliResponse::internal_error(e),
    };
    // K2's own page only, never the App's (its agent controls that one),
    // and only on a front door no App answers on.
    let page = match k2_set_password_page() {
        Ok(p) => p,
        Err(why) if code => {
            k2_core::log_debug!("[invites] owner reset for {}: code only ({why})", person.username);
            None
        }
        Err(why) => {
            return refusal(
                "409 Conflict",
                "front_door_unsafe",
                &format!("{why}. Fix the front door (Settings → Network → Custom Domains), or use --code and give the person the code yourself"),
            )
        }
    };
    if page.is_none() && !code {
        return refusal(
            "409 Conflict",
            "no_front_door",
            concat!("this box has no front door, so ", product_name!(), " has no set-password page of its own to send: use --code and give the person the code yourself"),
        );
    }
    // The stored email is never the default for anyone an agent or App
    // key touched (any tie: it could have chosen the address), nor for an
    // email from before this release the owner hasn't confirmed
    // (verification review 2026-10-26, item 1).
    let refused = match skin::ties::stored_email_refused(&person.id) {
        Ok(r) => r,
        Err(e) => return CliResponse::internal_error(e),
    };
    if !code && to.is_none() {
        if let Some(why) = refused {
            let because = if why == skin::ties::EMAIL_TIED {
                format!("an agent or App key set {} up and could have chosen the stored email", person.username)
            } else {
                format!("{}'s stored email is from before {PRODUCT_NAME} recorded who sets emails (an agent could have set it)", person.username)
            };
            return refusal(
                "409 Conflict",
                "email_unconfirmed",
                &format!("{because}, so a reset sent there could reach an agent: give an address you know is theirs (--to <email>) or get the link yourself (--code)"),
            );
        }
    }
    let recipient = to.clone().or_else(|| person.email.clone());
    if !code && recipient.is_none() {
        return refusal(
            "409 Conflict",
            "no_email",
            &format!("'{}' has no email: give one (--to), or get the link yourself (--code).", person.username),
        );
    }
    let sender = if code {
        None
    } else {
        match owner_reset_sender(&app, text(&v, &["from"])) {
            Ok(Some(s)) => Some(s),
            Ok(None) => {
                return refusal(
                    "409 Conflict",
                    "owner_sender_required",
                    "a reset mailed from a workspace's mailbox could be read by its agent, and this box has no system sender: pass --from <an address no agent reads>, or --code",
                )
            }
            Err(r) => return r,
        }
    };
    let by = By::Owner { actor: actor.to_string() };
    let sent_to = if code { None } else { recipient.as_deref() };
    // An owner reset lives K2's default (24 h), never the App's setting
    // (an App's agent sets that; verification review 2026-10-26, item 7).
    let ttl = invites::DEFAULT_RESET_TTL_SECS;
    let minted = match invites::mint(&person.id, &app, invites::PURPOSE_OWNER_RESET, ttl, sent_to.or(to.as_deref()), to.is_some(), None, actor) {
        Ok(m) => m,
        Err(invites::MintError::Throttled) => return refusal("429 Too Many Requests", "throttled", "wait a minute, then send it again"),
        Err(invites::MintError::TiedElsewhere) => return CliResponse::internal_error("an owner reset never ties"),
        Err(invites::MintError::OwnerResetPending) => return CliResponse::internal_error("an owner reset never waits for itself"),
        Err(invites::MintError::Store(e)) => return CliResponse::internal_error(e),
    };
    let Some(sender) = sender else {
        let r = match page {
            Some(page) => returned_link(&minted, &page, &person, &app, actor, "reset"),
            None => returned_code(&minted, &person, &app, actor),
        };
        if let (Some(a), true) = (&admin, r.status.starts_with("200")) {
            crate::skin_routes::notify_owner_of_admin_reset(a, &person.username, "a one-time link to set their own");
        }
        return r;
    };
    let page = page.unwrap_or_default();
    let to_addr = recipient.unwrap_or_default();
    let mail = Mail { purpose: invites::PURPOSE_OWNER_RESET, app: &app, to: &to_addr, person: &person, page: &page, sender: &sender, by: &by, settings: &settings };
    match dispatch(&mail, &minted) {
        Ok(d) => {
            audit("app_user_reset_link", actor, &format!("{} app={app} to={to_addr}", person.username));
            if let Some(a) = &admin {
                crate::skin_routes::notify_owner_of_admin_reset(a, &person.username, "a one-time link emailed to them");
            }
            delivered_json(d, &person, &app, &to_addr, &sender, minted.ttl_secs, "Reset link")
        }
        Err(r) => r,
    }
}

/// The owner's one-time code when the box has no front door page: the
/// person enters it on K2's set-password page once the box has one.
fn returned_code(minted: &invites::Minted, person: &skin::SkinPrincipal, app: &str, actor: &str) -> CliResponse {
    let exp = match invites::activate(&minted.id) {
        Ok(Some(e)) => e,
        Ok(None) => return CliResponse::internal_error("the link vanished"),
        Err(e) => return CliResponse::internal_error(e),
    };
    audit("app_user_reset_code", actor, &format!("{} app={app} returned to the owner", person.username));
    CliResponse::ok_json(
        json!({
            "ok": true,
            "username": person.username,
            "app": app,
            "delivered": "returned",
            "code": minted.token,
            "expiresAt": exp,
            "ttlSecs": minted.ttl_secs,
            "hint": "shown once: this box has no front door page, so give the person this code with the password they should set via POST /cli/skin/password/reset",
        })
        .to_string(),
    )
}

// ── an agent's reset (0.46.8) ────────────────────────────────────────

fn status_line(code: u16) -> &'static str {
    match code {
        403 => "403 Forbidden",
        404 => "404 Not Found",
        409 => "409 Conflict",
        429 => "429 Too Many Requests",
        502 => "502 Bad Gateway",
        _ => "500 Internal Server Error",
    }
}

/// `POST /cli/skin/users/reset-link` from an agent of `ws`, with the App-users
/// switch on (`k2 app user reset <u> --app <app> [--revoke]`). K2 mails the person
/// the App's reset link, to the email on the login, from the App's address and
/// under the workspace's mail governance, the same as `password.forgot` and an App
/// key's reset. The agent never gets the link: the person's mailbox does. Starting
/// a reset isn't setting a password, so it ties nobody; the person choosing a
/// password with it releases a tie. `revoke` takes back that login's unused links
/// on the App (never the owner's reset). A person who also signs in outside the
/// workspace is the owner's to reset: nothing is minted, one answer with a stranger.
pub fn handle_agent_reset(body: &[u8], actor: &str, ws: &str, is_post: bool) -> CliResponse {
    if !is_post {
        return method_not_allowed();
    }
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(username) = text(&v, &["username", "name"]) else { return usage("missing username") };
    if text(&v, &["to", "from"]).is_some() || v.get("code").and_then(Value::as_bool) == Some(true) {
        return owner_only("an agent's reset goes to the email on the login, from the App's address; only the owner sends it elsewhere or takes the link itself");
    }
    let not_here = || refusal("404 Not Found", "not_found", "no such App user on your workspace's Apps");
    let person = match principal(username) {
        Ok(Some(p)) => p,
        Ok(None) => return not_here(),
        Err(r) => return r,
    };
    let grants = match skin::list_grants() {
        Ok(g) => g,
        Err(e) => return CliResponse::internal_error(e),
    };
    if crate::skin_routes::has_box_login(&person.id, &grants) {
        return crate::skin_routes::box_login_refused(Some(ws), &person.username);
    }
    if skin::test_guests::get(&person.id).ok().flatten().is_some() {
        return owner_only(concat!("a test guest has no reset: set its password with ", cli_name!(), " app test-guest"));
    }
    let own: Vec<&str> = grants
        .iter()
        .filter(|g| g.subject_kind == "principal" && g.subject_id == person.id && g.kind == "app")
        .filter(|g| skin::ties::app_workspace(&g.target_id).as_deref() == Some(ws))
        .map(|g| g.target_id.as_str())
        .collect();
    let app = match text(&v, &["app", "appId"]) {
        Some(raw) => match crate::skin_routes::resolve_app_target(raw) {
            Ok(a) if own.contains(&a.as_str()) => a,
            Ok(_) => return not_here(),
            Err(e) => return usage(&e),
        },
        None => match own.as_slice() {
            [one] => one.to_string(),
            [] => return not_here(),
            _ => return usage("they sign in to several of your Apps: name one (--app)"),
        },
    };
    if v.get("revoke").and_then(Value::as_bool) == Some(true) {
        return revoke_links(&person, &app, false, actor);
    }
    // A login on one of this agent's Apps isn't enough: a person who also signs
    // in elsewhere has one password, and this App's page would see the new one.
    // The same rule as an App key's reset and a pass's forgot.
    let roles = match skin::list_roles() {
        Ok(r) => r,
        Err(e) => return CliResponse::internal_error(e),
    };
    if !crate::skin_routes::principal_in_workspace(&person, &roles, &grants, ws) {
        return not_here();
    }
    match app_key_reset(&app, username, actor) {
        Ok(out) => {
            let mut out = out;
            out["app"] = json!(app);
            CliResponse::ok_json(out.to_string())
        }
        Err((code, id, hint)) => refusal(status_line(code), id, &hint),
    }
}

/// Take back `person`'s unused links on `app`, audited.
fn revoke_links(person: &skin::SkinPrincipal, app: &str, owners_too: bool, actor: &str) -> CliResponse {
    match invites::void_for_app(&person.id, app, owners_too) {
        Ok(n) => {
            audit("app_user_links_revoked", actor, &format!("{} app={app} revoked={n}", person.username));
            skin::guest_rooms::audit_user_event(app, "app_user_links_revoked", actor, json!({ "username": person.username, "revoked": n }));
            CliResponse::ok_json(json!({ "ok": true, "username": person.username, "app": app, "revoked": n }).to_string())
        }
        Err(e) => CliResponse::internal_error(e),
    }
}

// ── an App key's reset (security review item 4) ──────────────────────

/// `/v1/apps/<id>/users/password-reset`: the App key never sees the token. The
/// reset link is mailed to their own email from that workspace's address under
/// its governance. Starting a reset ties nobody. `Err((status, code, hint))`.
pub fn app_key_reset(app: &str, username: &str, actor: &str) -> Result<Value, (u16, &'static str, String)> {
    let person = match principal(username) {
        Ok(Some(p)) => p,
        _ => return Err((404, "not_found", "no such App user".to_string())),
    };
    let Some(ws) = skin::ties::app_workspace(app) else { return Err((409, "app_gone", "this App's service is gone".to_string())) };
    let Some(email) = person.email.clone() else {
        return Err((409, "no_email", "a reset needs an email on the person".to_string()));
    };
    let settings = invites::settings(app).map_err(|e| (500, "store", e))?;
    let Some(page) = set_password_page(app, &settings) else {
        return Err((409, "no_set_password_page", no_page_hint(app)));
    };
    let by = By::App { ws: ws.clone(), actor: actor.to_string() };
    let sender = match invite_sender(app, Some(&ws), &by, None) {
        Ok(Some(s)) if s.gate != Gate::Off => s,
        Ok(Some(_)) => return Err((403, "gated", gated_hint())),
        Ok(None) => return Err((409, "no_mail", concat!("the App's workspace has no address it can send from (", cli_name!(), " hostmail create); the key never gets the link").to_string())),
        Err(r) => return Err((409, "no_mail", r.body)),
    };
    // A person tied to another workspace is never reset through this
    // App (its page would see the link; review item 5).
    if skin::ties::get(&person.id).map_err(|e| (500, "store", e))?.is_some_and(|t| t.workspace_id != ws) {
        return Err((409, skin::ties::TIED_ELSEWHERE, "this person is tied to another workspace; only the owner resets them".to_string()));
    }
    // The owner's reset is live: the App waits for it (app-user-profile
    // §5.4), and nothing is minted.
    if invites::owner_reset_pending(&person.id).map_err(|e| (500, "store", e))? {
        audit("blocked_by_owner_reset", actor, &format!("{} app={app} (App key reset)", person.username));
        return Err((409, OWNER_RESET_PENDING, "the owner sent this person a reset; it stays the only one until it is used or runs out".to_string()));
    }
    // At most 3 App reset mails per person a day, 10 per App an hour (U9).
    if !skin::guard::take_reset_mail(&person.id, app) {
        return Err((429, "rate_limited", "too many reset mails for this person or this App lately; try again later".to_string()));
    }
    let r = app_key_reset_send(app, &person, &ws, &email, &settings, &page, &sender, &by);
    if !matches!(r, Ok(ref v) if v["delivered"] == "sent") {
        skin::guard::return_reset_mail(&person.id, app);
    }
    if let Ok(out) = &r {
        let delivered = out["delivered"].as_str().unwrap_or("-");
        audit("app_user_reset_started", actor, &format!("{} app={app} delivered={delivered}", person.username));
        skin::guest_rooms::audit_user_event(app, "app_user_reset_started", actor, json!({ "username": person.username, "delivered": delivered }));
    }
    r
}

#[allow(clippy::too_many_arguments)]
fn app_key_reset_send(
    app: &str,
    person: &skin::SkinPrincipal,
    ws: &str,
    email: &str,
    settings: &invites::InviteSettings,
    page: &str,
    sender: &Sender,
    by: &By,
) -> Result<Value, (u16, &'static str, String)> {
    let (ws, email) = (ws.to_string(), email.to_string());
    let minted = match invites::mint(&person.id, app, invites::PURPOSE_RESET, settings.reset_ttl_secs, Some(&email), false, Some((&ws, skin::ties::REASON_APP_KEY)), by.actor()) {
        Ok(m) => m,
        Err(invites::MintError::Throttled) => return Err((429, "throttled", "wait a minute".to_string())),
        Err(invites::MintError::TiedElsewhere) => return Err((409, skin::ties::TIED_ELSEWHERE, "this person is tied to another workspace; only the owner resets them".to_string())),
        Err(invites::MintError::OwnerResetPending) => return Err((409, OWNER_RESET_PENDING, "the owner sent this person a reset; it stays the only one until it is used or runs out".to_string())),
        Err(invites::MintError::Store(e)) => return Err((500, "store", e)),
    };
    let mail = Mail { purpose: invites::PURPOSE_RESET, app, to: &email, person, page, sender, by, settings };
    match dispatch(&mail, &minted) {
        Ok(Delivered::Sent { expires_at, .. }) => Ok(json!({ "ok": true, "username": person.username, "delivered": "sent", "sentTo": email, "expiresAt": expires_at })),
        Ok(Delivered::Held { .. }) => Ok(json!({ "ok": true, "username": person.username, "delivered": "held", "sentTo": email })),
        Err(r) => Err((502, "not_sent", serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v["error"]["hint"].as_str().map(str::to_string)).unwrap_or(r.body))),
    }
}

// ── an App's forgot (S0 follow-up) ───────────────────────────────────

/// An App's `password.forgot` for a guest its pass may reset (`ws`: the
/// workspace it matched): a `reset` link mailed to the guest's own email
/// from that workspace's address, under its governance. The caller always
/// answers the bare `{ok:true}`; a guest with no password or email, no
/// set-password page, no mail path or mail off sends nothing (logged).
pub fn forgot_by_pass(pass: &skin::SkinPass, username: &str) {
    // Off the request thread (vs-live U22): who the name is, whether the
    // pass may reset them, the settings, the mint and the mail all happen
    // here, so the answer takes the same time for every name.
    let (pass, username) = (pass.clone(), username.to_string());
    let spawned = std::thread::Builder::new().name("k2-app-forgot".into()).spawn(move || forgot_by_pass_now(&pass, &username));
    if let Err(e) = spawned {
        k2_core::log_debug!("[invites] forgot thread: {e}");
    }
}

/// [`forgot_by_pass`] on the calling thread.
pub fn forgot_by_pass_now(pass: &skin::SkinPass, username: &str) {
    let skip = |why: &str| k2_core::log_debug!("[invites] forgot via pass {} for {username}: nothing sent ({why})", pass.id);
    let person = match principal(username) {
        Ok(Some(p)) => p,
        _ => return skip("no such guest"),
    };
    let ws = match crate::skin_routes::pass_may_reset(pass, &person) {
        Ok(Some(ws)) => ws,
        _ => return skip("not a guest this pass may reset"),
    };
    let ws = ws.as_str();
    let (Some(email), true) = (person.email.clone(), person.has_password) else {
        return skip("no password or no email");
    };
    let app = if pass.app.is_empty() { skin::HOST_APP_ID.to_string() } else { pass.app.clone() };
    let settings = match invites::settings(&app) {
        Ok(s) => s,
        Err(e) => return skip(&e),
    };
    let Some(page) = set_password_page(&app, &settings) else { return skip("no set-password page") };
    let by = By::App { ws: ws.to_string(), actor: format!("pass:{}", pass.id) };
    let sender = match invite_sender(&app, Some(ws), &by, None) {
        Ok(Some(s)) if s.gate != Gate::Off => s,
        Ok(Some(_)) => return skip("outbound mail is off for the workspace"),
        Ok(None) => return skip("no address to send from"),
        Err(r) => return skip(&r.body),
    };
    // A person tied to another workspace gets nothing (the mint refuses
    // too); checked before a mail budget is spent.
    match skin::ties::get(&person.id) {
        Ok(Some(t)) if t.workspace_id != ws => return skip("tied to another workspace"),
        Ok(_) => {}
        Err(e) => return skip(&e),
    }
    match invites::owner_reset_pending(&person.id) {
        Ok(false) => {}
        Ok(true) => {
            audit("blocked_by_owner_reset", by.actor(), &format!("{} app={app} (forgot)", person.username));
            return skip("the owner's reset is live");
        }
        Err(e) => return skip(&e),
    }
    // U9: per person and per App mail budgets, before the mint.
    if !skin::guard::take_reset_mail(&person.id, &app) {
        return skip("over a reset mail budget");
    }
    // U10: a request from outside never voids the person's live link.
    let minted = match invites::mint_requested(&person.id, &app, settings.reset_ttl_secs, Some(&email), Some((ws, skin::ties::REASON_APP_RESET)), by.actor()) {
        Ok(m) => m,
        Err(e) => {
            skin::guard::return_reset_mail(&person.id, &app);
            return skip(&format!("{e:?}"));
        }
    };
    let mail = Mail { purpose: invites::PURPOSE_RESET, app: &app, to: &email, person: &person, page: &page, sender: &sender, by: &by, settings: &settings };
    match dispatch(&mail, &minted) {
        Ok(_) => {
            audit("app_user_forgot", by.actor(), &format!("{} app={app}", person.username));
            // A platform pass names no App: the person's own Apps in that workspace.
            let apps: Vec<String> = if app == skin::HOST_APP_ID {
                crate::skin_routes::apps_of_principal(&person.id).into_iter().filter(|a| skin::ties::app_workspace(a).as_deref() == Some(ws)).collect()
            } else {
                vec![app.clone()]
            };
            for a in &apps {
                skin::guest_rooms::audit_user_event(a, "app_user_reset_started", by.actor(), json!({ "username": person.username, "door": "forgot", "delivered": "sent" }));
            }
        }
        Err(r) => {
            skin::guard::return_reset_mail(&person.id, &app);
            skip(&r.body)
        }
    }
}

// ── POST /cli/skin/access/invites ────────────────────────────────────

fn ttl_field(v: &Value, key: &str) -> Result<Option<Option<i64>>, CliResponse> {
    match v.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) if s.trim().is_empty() || s.trim() == "default" => Ok(Some(None)),
        Some(Value::String(s)) => invites::parse_ttl(s).map(|t| Some(Some(t))).map_err(|e| usage(&e)),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(t) if (invites::MIN_TTL_SECS..=invites::MAX_TTL_SECS).contains(&t) => Ok(Some(Some(t))),
            _ => Err(usage("a link lives between 15 minutes and 30 days (seconds, or 15m / 72h / 30d)")),
        },
        _ => Err(usage(&format!("{key}: a duration like 72h, or null for the default"))),
    }
}

fn text_field(v: &Value, key: &str) -> Result<Option<Option<String>>, CliResponse> {
    match v.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        _ => Err(usage(&format!("{key}: text, or null for {PRODUCT_NAME}'s own"))),
    }
}

/// `POST /cli/skin/access/invites {app, inviteTtl?, resetTtl?,
/// setPasswordUrl?, inviteSubject?, inviteBody?, resetSubject?,
/// resetBody?, maxDevices?}`: the owner, or the App's own agent with
/// "…manage them end to end" (who builds the App). `null` (or "") puts a
/// field back to K2's. `maxDevices` (0.46.8, 1 to 20, default 20) is how many
/// devices one person may keep signed in to this App; the box login (`host`)
/// has no cap of its own. The answer carries `maxDevices` beside `settings`.
/// A GET-free route: read them with `GET /cli/skin/access?app=`.
pub fn handle_settings(body: &[u8], who: &crate::caller_who::Who, is_post: bool) -> CliResponse {
    if !is_post {
        return method_not_allowed();
    }
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(raw_app) = text(&v, &["app", "appId"]) else { return usage("name the App (app)") };
    let app = match crate::skin_routes::resolve_app_target(raw_app) {
        Ok(a) => a,
        Err(e) => return usage(&e),
    };
    let app_ws = skin::ties::app_workspace(&app);
    let allowed = may_set_invite_settings(who, &app, app_ws.as_deref());
    if !allowed {
        return owner_only(concat!("only the owner, or this App's own agent with \"…and manage them end to end\" on (", cli_name!(), " app access), sets an App's login settings"));
    }
    let patch = (|| -> Result<invites::InviteSettingsPatch, CliResponse> {
        Ok(invites::InviteSettingsPatch {
            invite_ttl_secs: ttl_field(&v, "inviteTtl")?,
            reset_ttl_secs: ttl_field(&v, "resetTtl")?,
            set_password_url: text_field(&v, "setPasswordUrl")?,
            invite_subject: text_field(&v, "inviteSubject")?,
            invite_body: text_field(&v, "inviteBody")?,
            reset_subject: text_field(&v, "resetSubject")?,
            reset_body: text_field(&v, "resetBody")?,
        })
    })();
    let patch = match patch {
        Ok(p) => p,
        Err(r) => return r,
    };
    // Checked before anything is written: one refused field changes nothing.
    let max_devices: Option<Option<i64>> = match v.get("maxDevices") {
        None => None,
        Some(_) if app == skin::HOST_APP_ID => return usage("maxDevices is per published App, never the box login (host): name the App"),
        Some(Value::Null) => Some(None),
        Some(x) => match x.as_i64().map(|n| app_login::check_max_devices(n).map(|()| n)) {
            Some(Ok(n)) => Some(Some(n)),
            Some(Err(e)) => return usage(&e),
            None => return usage(concat!("maxDevices: a whole number from 1 to 20, or null for ", product_name!(), "'s default (20)")),
        },
    };
    let actor = who.label();
    let hosts = page_hosts(&app);
    match invites::set_settings(&app, &patch, &hosts, &actor) {
        Ok(s) => {
            audit("app_invite_settings", &actor, &format!("app={app} invite={}s reset={}s", s.invite_ttl_secs, s.reset_ttl_secs));
            if let Some(cap) = max_devices {
                if let Err(e) = app_login::set_max_devices(&app, cap, &actor) {
                    return CliResponse::internal_error(e);
                }
                audit("app_max_devices", &actor, &format!("app={app} max={}", cap.map_or("default".to_string(), |n| n.to_string())));
            }
            let login = match app_login::settings(&app) {
                Ok(l) => l,
                Err(e) => return CliResponse::internal_error(e),
            };
            CliResponse::ok_json(json!({ "ok": true, "app": app, "settings": s, "maxDevices": login.max_devices }).to_string())
        }
        Err(e) => usage(&e),
    }
}

/// Who sets an App's invite settings (security review item 8): the owner
/// (owner token or an Owner login), or the App's own agent with "…manage
/// them end to end" for its own App, never the box login (`host`). A K2
/// shell tab is not the owner here.
pub fn may_set_invite_settings(who: &crate::caller_who::Who, app: &str, app_ws: Option<&str>) -> bool {
    use crate::caller_who::Who;
    match who {
        Who::Owner | Who::Login { role: k2_core::connect_users::Role::Owner, .. } => true,
        Who::Agent { project_id, .. } => {
            app != skin::HOST_APP_ID
                && app_ws == Some(project_id.as_str())
                && crate::apps::access::level(project_id) == crate::apps::access::Level::Full
        }
        _ => false,
    }
}

/// Hosts an App's set-password page may be on: its own public domains and
/// this box's front door (K2's).
fn page_hosts(app: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    if app != skin::HOST_APP_ID {
        let name = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::published_services::get_by_id(&conn, app).ok().flatten().map(|s| s.name).unwrap_or_default()
        };
        for o in crate::apps::origins::for_service(app, &name) {
            if let Some((_, h, _)) = invites::url_host(&o) {
                hosts.push(h);
            }
        }
    }
    if let Some((_, h, _)) = skin::effective_front_door().ok().and_then(|d| d.url).and_then(|u| invites::url_host(&u)) {
        hosts.push(h);
    }
    hosts.sort();
    hosts.dedup();
    hosts
}

// ── the owner's card (§5.5) ──────────────────────────────────────────

/// The card's action id ([`crate::action_cards::run`]).
pub const CARD_ACTION: &str = "app_user.reset";
/// Retired (verification review 2026-10-26, items 1 and 8): a tied person's
/// stored email is never a reset target. Answered like [`CARD_SHOW_LINK`]
/// on cards posted before.
pub const CARD_SEND: &str = "Send reset link";
pub const CARD_OTHER_EMAIL: &str = "Send to another email…";
pub const CARD_SHOW_LINK: &str = "Show a one-time link";
pub const CARD_NOT_NOW: &str = "Not now";

fn notified() -> &'static Mutex<std::collections::HashSet<String>> {
    static SET: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    SET.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// What the owner gave that waits: "the box login", "App Meet", "room
/// Sales", "files:download", "chat".
fn waiting_parts(tie: &skin::ties::Tie, grants: &[skin::SkinGrant], roles: &[skin::SkinRole]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    for g in grants.iter().filter(|g| g.subject_kind == "principal" && g.subject_id == tie.principal_id && g.enabled) {
        if g.kind != "app" {
            push(g.kind.clone());
            continue;
        }
        if g.target_id == skin::HOST_APP_ID {
            if !tie.host_ok {
                push("the box login".to_string());
                continue;
            }
        } else if skin::ties::app_workspace(&g.target_id).as_deref() != Some(tie.workspace_id.as_str()) {
            push(format!("App {}", app_label(&g.target_id)));
            continue;
        }
        let policy: skin::RoomPolicy = match g.role_id.as_deref() {
            Some(rid) => roles.iter().find(|r| r.id == rid).map(|r| r.room_policy.clone()).unwrap_or_default(),
            None => skin::parse_rooms_json(g.scope.as_deref()).into_iter().map(|r| (r, Vec::new())).collect(),
        };
        let approved = skin::ties::app_rooms(&g.target_id).unwrap_or_default();
        for (room, caps) in policy {
            if !skin::ties::room_inside(tie, &g.target_id, &approved, &room) {
                push(format!("room {}", crate::apps::routes::ws_handle(&room)));
            } else {
                for c in caps.iter().filter(|c| skin::PERSON_ONLY_CAPS.contains(&c.as_str())) {
                    push(c.clone());
                }
            }
        }
    }
    out
}

/// After an owner's skin write: queue a [`sweep_pending_now`] on a
/// background thread, so posting a card never holds up the owner's write.
/// One sweep runs at a time; writes during it ask for one more.
pub fn sweep_pending() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static AGAIN: AtomicBool = AtomicBool::new(false);
    AGAIN.store(true, Ordering::SeqCst);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("k2-tie-sweep".into()).spawn(|| loop {
        while AGAIN.swap(false, Ordering::SeqCst) {
            sweep_pending_now();
        }
        RUNNING.store(false, Ordering::SeqCst);
        // A write that came in between the last check and now.
        if !AGAIN.load(Ordering::SeqCst) || RUNNING.swap(true, Ordering::SeqCst) {
            break;
        }
    });
    if let Err(e) = spawned {
        RUNNING.store(false, Ordering::SeqCst);
        k2_core::log_debug!("[invites] pending sweep thread: {e}");
    }
}

/// Each tied person whose grants now reach past their ceiling gets one
/// card on their tie's Thread (an inbox note when that workspace has no
/// Thread). One per person while it stays pending; nothing again until it
/// clears and comes back.
pub fn sweep_pending_now() {
    let tied = match crate::skin_routes::tie_display() {
        Ok(t) => t,
        Err(e) => {
            k2_core::log_debug!("[invites] pending sweep: {e}");
            return;
        }
    };
    let pending: Vec<&crate::skin_routes::TieDisplay> = tied.values().filter(|t| t.pending).collect();
    {
        let mut seen = notified().lock().unwrap_or_else(|e| e.into_inner());
        seen.retain(|pid| tied.get(pid).is_some_and(|t| t.pending));
    }
    if pending.is_empty() {
        return;
    }
    let (Ok(grants), Ok(roles), Ok(people)) = (skin::list_grants(), skin::list_roles(), skin::list_principals()) else { return };
    for t in pending {
        let pid = &t.tie.principal_id;
        if !notified().lock().unwrap_or_else(|e| e.into_inner()).insert(pid.clone()) {
            continue;
        }
        let Some(p) = people.iter().find(|p| &p.id == pid) else { continue };
        if let Err(e) = post_card(t, p, &grants, &roles) {
            k2_core::log_debug!("[invites] card for {}: {e}", p.username);
        }
    }
}

fn card_text(t: &crate::skin_routes::TieDisplay, p: &skin::SkinPrincipal, grants: &[skin::SkinGrant], roles: &[skin::SkinRole]) -> (String, String) {
    let agent = k2_core::workspace_session_handles::workspace_address_name_shared(&t.tie.workspace_id).unwrap_or_else(|_| t.handle.clone());
    let u = &p.username;
    let did: Vec<String> = t
        .tie
        .reasons
        .iter()
        .map(|r| match r.as_str() {
            "created" => format!("created {u}"),
            "password" => format!("set {u}'s password"),
            "email" => format!("set {u}'s email"),
            "invite" => format!("invited {u}"),
            _ => format!("made {u} through an App key"),
        })
        .collect();
    let parts = waiting_parts(&t.tie, grants, roles);
    let what = if parts.is_empty() { "more access".to_string() } else { parts.join(", ") };
    let to = match p.email.as_deref() {
        Some(e) => format!("{agent} could have chosen the stored email ({e}), so the reset never goes there: send it to an email you know is theirs, or get a one-time link to hand them."),
        None => format!("{u} has no email: send it to an email you know is theirs, or get a one-time link to hand them."),
    };
    let title = format!("Extra access for {u} waits for their own password");
    let body = format!(
        "{title}\n\n{agent} {}, so the extra access you gave ({what}) starts only after {u} chooses their own password ({agent}'s App can ask them to, or you can send a link). Until then {u} keeps {agent}'s workspace access.\n{to}",
        did.join(" and ")
    );
    (title, body)
}

fn post_card(t: &crate::skin_routes::TieDisplay, p: &skin::SkinPrincipal, grants: &[skin::SkinGrant], roles: &[skin::SkinRole]) -> Result<(), String> {
    let (title, prompt) = card_text(t, p, grants, roles);
    let action = k2_core::overlay::CardAction {
        id: CARD_ACTION.to_string(),
        params: json!({ "username": p.username, "principalId": p.id }),
        dedupe: p.id.clone(),
        result: None,
        view: None,
    };
    // A tied person's stored email is never offered (item 1), and nothing
    // here fails for want of a sender: both ways go through the owner's
    // terminal or Settings (item 8).
    let options: Vec<&str> = vec![CARD_SHOW_LINK, CARD_OTHER_EMAIL, CARD_NOT_NOW];
    match crate::overlay_routes::present_action_card(
        None,
        &t.tie.workspace_id,
        &prompt,
        &options,
        action,
        false,
        k2_core::overlay::now_secs() + k2_core::overlay::DEFAULT_CARD_EXPIRY_SECS,
        crate::overlay_routes::CardAudience::AgentPost,
    )? {
        crate::overlay_routes::Presented::Card { .. } | crate::overlay_routes::Presented::Waiting { .. } => Ok(()),
        crate::overlay_routes::Presented::NoThread => {
            let body = format!(
                "{prompt}\n\nFrom a terminal outside {PRODUCT_NAME}: {CLI_NAME} app user reset {u} --code (a one-time link to hand them), or --to <email> --from <an address no agent reads>. Or Settings → User Access → {u}.",
                u = p.username
            );
            crate::feedback_routes::file_owners_only_notice(&t.tie.workspace_id, &t.handle, &title, &body).map(|_| ())
        }
    }
}

/// A person tapped the card (`by`: `owner` or a login). Nothing is sent
/// or minted from a Thread, and the link is never shown on one (the agent
/// reads it): each answer says where the owner gets it.
pub fn run_card(params: &Value, answer: &str, _by: &str) -> Result<Value, String> {
    let u = params["username"].as_str().filter(|s| !s.is_empty()).ok_or("the card names nobody")?;
    match answer {
        CARD_SHOW_LINK | CARD_SEND => Ok(json!({
            "message": format!("Get the one-time link where the agent can't see it: {CLI_NAME} app user reset {u} --code from a terminal outside {PRODUCT_NAME}, or Settings → User Access → {u} → Show a one-time link. Hand it to {u} yourself.")
        })),
        CARD_OTHER_EMAIL => Ok(json!({
            "message": format!("Mail it to an address you know is theirs: {CLI_NAME} app user reset {u} --to <email> --from <an address no agent reads> from a terminal outside {PRODUCT_NAME}, or Settings → User Access → {u}.")
        })),
        _ => Ok(json!({ "message": "Not now. Settings → User Access shows who is waiting." })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A K5 server that kept `<label>.k2.dev` (blocker 3): an App's label
    /// host is under the zone the box is served in (both, served in both),
    /// so it is never taken for K2's own front door there.
    #[test]
    fn brand_rule_app_hosts_follow_the_zone_the_box_is_served_in() {
        let _db = k2_core::db::scoped_for_test();
        let held = crate::held_names_tests::HeldBox::paired("box");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::published_services::insert(&conn, "ws-iz", "jobs", "app", "/x", 0, "tunnel", "running", "cmd", "").expect("service");
        }
        let built = format!("jobs.box.{}", k2_core::hosts::ZONE);
        assert!(app_hosts().contains(&built), "no list: the build's zone");
        let Some(kept) = crate::held_names_tests::other_zone() else {
            return; // a partner: no list in our zones is its
        };
        held.hold("box", &[kept], 1);
        let hosts = app_hosts();
        let kept_host = format!("jobs.box.{kept}");
        assert!(hosts.contains(&kept_host) && !hosts.contains(&built), "held on {kept}: {hosts:?}");
        assert!(front_door_base(&format!("https://{kept_host}"), &hosts).is_err(), "an App's host is never the front door");
        held.hold("box", &[kept, k2_core::hosts::ZONE], 2);
        let hosts = app_hosts();
        assert!(hosts.contains(&kept_host) && hosts.contains(&built), "served in both: {hosts:?}");
    }

    /// Verification review 2026-10-26, item 2: K2's own page only on an
    /// https front door (or exact localhost) that no App answers on.
    #[test]
    fn the_owner_reset_page_needs_a_safe_front_door() {
        let apps = vec!["shop.rosita.k2.dev".to_string(), "shop.example.com".to_string()];
        assert_eq!(front_door_base("https://rosita.k2.dev/", &apps).unwrap(), "https://rosita.k2.dev");
        assert_eq!(front_door_base("http://localhost:7001", &apps).unwrap(), "http://localhost:7001");
        for bad in ["http://rosita.k2.dev", "https://shop.rosita.k2.dev", "https://SHOP.example.com/", "http://localhost.evil.example", "ftp://x", "https://u@rosita.k2.dev"] {
            assert!(front_door_base(bad, &apps).is_err(), "{bad}");
        }
    }

    /// Mailed links (email confirm / stop): the stored front door wins;
    /// with none stored, the box's own tunnel URL (never a derived
    /// `skin.<sub>` host the relay may not route); never an App's host.
    #[test]
    fn mailed_links_use_the_stored_door_else_the_box_host_never_an_app() {
        let apps = vec!["shop.box.k2.dev".to_string(), "shop.example.com".to_string()];
        let base = |s: Option<&str>, b: Option<&str>| mail_link_base(s, b, &apps);
        // No stored door: the box's main host.
        let got = base(None, Some("https://box.k2.dev")).expect("box host is safe").expect("a base");
        assert_eq!(got, "https://box.k2.dev");
        assert!(!got.contains("skin."), "{got}");
        let got = base(Some("  "), Some("https://box.k2.dev/")).expect("blank stored door is none").expect("a base");
        assert_eq!(got, "https://box.k2.dev");
        // A stored door wins over the box host.
        let got = base(Some("https://box.brand.test/"), Some("https://box.k2.dev")).expect("stored is safe").expect("a base");
        assert_eq!(got, "https://box.brand.test");
        // An App's host is refused, stored or not; plain http too.
        for (stored, boxu) in [
            (Some("https://shop.box.k2.dev"), Some("https://box.k2.dev")),
            (Some("https://SHOP.example.com/"), None),
            (None, Some("https://shop.box.k2.dev")),
            (Some("http://box.brand.test"), Some("https://box.k2.dev")),
        ] {
            let r = base(stored, boxu);
            assert!(r.is_err(), "{stored:?} / {boxu:?} must be refused, got {r:?}");
        }
        // Neither: no base.
        assert_eq!(base(None, None), Ok(None));
    }

    /// App invite / reset mails: the App's own page wins; a stored front
    /// door keeps its `/reset`; with none stored, K2's own page on the
    /// box's main host (never `skin.<sub>`); never an App's host.
    #[test]
    fn app_invite_pages_fall_back_to_k2s_page_on_the_box_host() {
        let apps = vec!["shop.box.k2.dev".to_string()];
        let page = |own: Option<&str>, stored: Option<&str>, b: Option<&str>| app_set_password_page(own, stored, b, &apps);
        assert_eq!(page(Some("https://shop.example.com/pw"), Some("https://door.test"), Some("https://box.k2.dev")).as_deref(), Some("https://shop.example.com/pw"));
        assert_eq!(page(None, Some("https://door.test/"), Some("https://box.k2.dev")).as_deref(), Some("https://door.test/reset"));
        assert_eq!(page(None, None, Some("https://box.k2.dev")).as_deref(), Some("https://box.k2.dev/cli/skin/password/set"));
        assert_eq!(page(None, Some(" "), Some("https://box.k2.dev")).as_deref(), Some("https://box.k2.dev/cli/skin/password/set"));
        assert_eq!(page(None, Some("ftp://door.test"), Some("https://box.k2.dev")), None, "a stored non-http door stays none");
        assert_eq!(page(None, None, Some("https://shop.box.k2.dev")), None, "never an App's host");
        assert_eq!(page(None, None, Some("http://box.k2.dev")), None, "https only");
        assert_eq!(page(None, None, None), None);
    }

    /// Item 8: every card answer works without a sender and mints nothing
    /// (an old card's Send reads as Show a one-time link).
    #[test]
    fn card_answers_point_to_the_owners_terminal() {
        let params = json!({ "username": "tina" });
        for answer in [CARD_SHOW_LINK, CARD_SEND] {
            let v = run_card(&params, answer, "owner").expect(answer);
            let m = v["message"].as_str().unwrap();
            assert!(m.contains(&format!("{} app user reset tina --code", k2_core::brand::CLI_NAME)) && !m.contains("k2inv_"), "{m}");
        }
        let m = run_card(&params, CARD_OTHER_EMAIL, "owner").unwrap()["message"].as_str().unwrap().to_string();
        assert!(m.contains("--to <email> --from"), "{m}");
    }

    #[test]
    fn ttl_words_read_like_people_write() {
        assert_eq!(ttl_words(72 * 3600), "72 hours");
        assert_eq!(ttl_words(24 * 3600), "24 hours");
        assert_eq!(ttl_words(3600), "1 hour");
        assert_eq!(ttl_words(15 * 60), "15 minutes");
        assert_eq!(ttl_words(30 * 86_400), "30 days");
    }

    #[test]
    fn both_routes_refuse_a_get() {
        let r = handle_invite(b"{}", "owner-token", None, false);
        assert_eq!(r.status, "405 Method Not Allowed", "{}", r.body);
        let r = handle_reset_link(b"{}", "owner-token", false);
        assert_eq!(r.status, "405 Method Not Allowed", "{}", r.body);
    }
}
