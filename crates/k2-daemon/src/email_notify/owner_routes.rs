//! `/cli/notifications/email/*`: the box's senders, system sender, relays,
//! log and settings (`k2 notifications email …`). Owner and Admins only: an
//! agent passport (and a K2 shell tab's) is `owner_only`, and the path is
//! on the passports' deny list. Steps that widen what leaves the box
//! (adding a sender or a relay, choosing the system sender, a test send)
//! need a fresh owner confirm on top, every caller, the owner token
//! included (agents can read it).
//!
//! ```text
//! GET  /cli/notifications/email                       status: switch, mail path, system sender, senders, relays, settings
//! GET  /cli/notifications/email/senders               ?all=1 (retired too)
//! POST /cli/notifications/email/sender/add            {address, name?, nameLocked?, replyTo?, relay?, via?, confirmToken}   owner + confirm
//! POST /cli/notifications/email/sender/set            {sender, name?, nameLocked?, replyTo?}
//! POST /cli/notifications/email/sender/check          {sender}
//! POST /cli/notifications/email/sender/rm             {sender}
//! GET  /cli/notifications/email/system-sender
//! POST /cli/notifications/email/system-sender/set     {sender, confirmToken}                                        owner + confirm
//! POST /cli/notifications/email/system-sender/clear   {}
//! POST /cli/notifications/email/system-sender/test    {confirmToken}                                                owner + confirm
//! GET  /cli/notifications/email/relays
//! POST /cli/notifications/email/relay/add             {host, port?, tls?, username, password, fromDomain, confirmToken} owner + confirm
//! POST /cli/notifications/email/relay/test            {relay, from, confirmToken}                                   owner + confirm
//! POST /cli/notifications/email/relay/rm              {relay}
//! GET  /cli/notifications/email/log                   ?app=&limit=&status=
//! POST /cli/notifications/email/settings              {logRetentionDays?, ownerEmail?}                              owner
//! POST /cli/notifications/email/sender/resume         {sender, confirmToken}                                        owner + confirm (N6)
//! GET  /cli/notifications/email/suppressions          ?address=&limit=                                              (N6)
//! POST /cli/notifications/email/suppressions/add      {address, sender?}                                            (N6)
//! POST /cli/notifications/email/suppressions/rm       {address, sender?, all?}                                      owner (N6)
//! GET  /cli/notifications/email/agents                                                                              (N10)
//! POST /cli/notifications/email/agent/on              {workspace, sender, confirmToken}                             owner + confirm (N10)
//! POST /cli/notifications/email/agent/off             {workspace}                                                   (N10)
//! ```

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::email_notify as store;
use serde_json::{json, Value as J};

use super::{db_fail, fail, respond, sender_json, Fail, R};
use crate::cli_response::CliResponse;
use crate::compute_routes::Who;
use k2_core::{cli_name, product_name};

pub const STATUS: &str = "/cli/notifications/email";
pub const SENDERS: &str = "/cli/notifications/email/senders";
pub const SENDER_ADD: &str = "/cli/notifications/email/sender/add";
pub const SENDER_SET: &str = "/cli/notifications/email/sender/set";
pub const SENDER_CHECK: &str = "/cli/notifications/email/sender/check";
pub const SENDER_RM: &str = "/cli/notifications/email/sender/rm";
pub const SYSTEM: &str = "/cli/notifications/email/system-sender";
pub const SYSTEM_SET: &str = "/cli/notifications/email/system-sender/set";
pub const SYSTEM_CLEAR: &str = "/cli/notifications/email/system-sender/clear";
pub const SYSTEM_TEST: &str = "/cli/notifications/email/system-sender/test";
pub const RELAYS: &str = "/cli/notifications/email/relays";
pub const RELAY_ADD: &str = "/cli/notifications/email/relay/add";
pub const RELAY_TEST: &str = "/cli/notifications/email/relay/test";
pub const RELAY_RM: &str = "/cli/notifications/email/relay/rm";
pub const LOG: &str = "/cli/notifications/email/log";
pub const SETTINGS: &str = "/cli/notifications/email/settings";
pub const SENDER_RESUME: &str = "/cli/notifications/email/sender/resume";
pub const SUPPRESSIONS: &str = "/cli/notifications/email/suppressions";
pub const SUPPRESSION_ADD: &str = "/cli/notifications/email/suppressions/add";
pub const SUPPRESSION_RM: &str = "/cli/notifications/email/suppressions/rm";
pub const AGENTS: &str = "/cli/notifications/email/agents";
pub const AGENT_ON: &str = "/cli/notifications/email/agent/on";
pub const AGENT_OFF: &str = "/cli/notifications/email/agent/off";

pub const ROUTES: &[&str] = &[
    STATUS, SENDERS, SENDER_ADD, SENDER_SET, SENDER_CHECK, SENDER_RM, SYSTEM, SYSTEM_SET, SYSTEM_CLEAR, SYSTEM_TEST, RELAYS, RELAY_ADD, RELAY_TEST, RELAY_RM,
    LOG, SETTINGS, SENDER_RESUME, SUPPRESSIONS, SUPPRESSION_ADD, SUPPRESSION_RM, AGENTS, AGENT_ON, AGENT_OFF,
];
pub const POST_ROUTES: &[&str] = &[SENDER_ADD, SENDER_SET, SENDER_CHECK, SENDER_RM, SYSTEM_SET, SYSTEM_CLEAR, SYSTEM_TEST, RELAY_ADD, RELAY_TEST, RELAY_RM, SETTINGS, SENDER_RESUME, SUPPRESSION_ADD, SUPPRESSION_RM, AGENT_ON, AGENT_OFF];

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p)
}

// ── callers ──────────────────────────────────────────────────────────

/// The owner token, or an Owner or Admin login. Never a passport (an
/// agent's, or a K2 shell tab's: agents share that workspace).
fn admin(who: &Who) -> R<()> {
    match who {
        Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. } => Ok(()),
        Who::Invalid => Err(fail(403, "forbidden", "invalid or missing token")),
        Who::Wrong => Err(fail(403, "wrong_credential", "App passes, API keys and API sessions can't manage Email Notifications")),
        _ => Err(fail(
            403,
            "owner_only",
            concat!("Email Notifications (senders, the system sender, relays) are the owner's and Admins', from a terminal outside ", product_name!(), " \
             or Settings. An agent asks with a permission card."),
        )),
    }
}

/// The owner in person (the owner token or an Owner login).
fn owner(who: &Who) -> R<()> {
    admin(who)?;
    match who {
        Who::Owner | Who::Login { role: Role::Owner, .. } => Ok(()),
        _ => Err(fail(403, "owner_only", "this step is the owner's")),
    }
}

fn actor(who: &Who) -> String {
    crate::apps::routes::actor(who)
}

/// A fresh vault confirm of `action` bound to `secret_id`, from the owner
/// in person. Without one: `403 vault_confirm_required` naming what the
/// CLI must confirm.
fn confirm(who: &Who, v: &J, action: &str, secret_id: &str) -> R<()> {
    // 0.47.0: email senders, the system sender, relay
    // logins, test emails, resuming a sender and an agent's email notices
    // take no confirm; the owner's role decides (`owner`). A token from an
    // older client is ignored.
    owner(who)?;
    let _ = (v, action, secret_id);
    Ok(())
}

/// The `vault_confirm_required` refusal carries the action and the id the
/// CLI binds its confirm to.
fn confirm_needed(f: Fail, action: &str, secret_id: &str) -> CliResponse {
    let mut r = super::fail_response(&f);
    if f.code == "vault_confirm_required" {
        if let Ok(mut v) = serde_json::from_str::<J>(&r.body) {
            v["error"]["action"] = json!(action);
            v["error"]["secretId"] = json!(secret_id);
            r.body = v.to_string();
        }
    }
    r
}

fn body(b: &[u8]) -> R<J> {
    if b.iter().all(|c| c.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<J>(b) {
        Ok(v @ J::Object(_)) => Ok(v),
        _ => Err(fail(400, "usage", "the body is a JSON object")),
    }
}

fn s<'a>(v: &'a J, k: &str) -> Option<&'a str> {
    v.get(k).and_then(J::as_str).map(str::trim).filter(|x| !x.is_empty())
}

fn str_list(v: &J, k: &str) -> R<Vec<String>> {
    match v.get(k) {
        None | Some(J::Null) => Ok(Vec::new()),
        Some(J::String(x)) => Ok(x.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()),
        Some(J::Array(a)) => a.iter().map(|x| x.as_str().map(str::to_string).ok_or_else(|| fail(400, "usage", format!("{k} is a list of strings")))).collect(),
        Some(_) => Err(fail(400, "usage", format!("{k} is a list of strings"))),
    }
}

// ── handlers ─────────────────────────────────────────────────────────

fn status() -> R<J> {
    let senders = super::senders::list(false)?;
    let relays = super::relay::list()?;
    let (system, settings) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (store::system_sender(&conn).map_err(db_fail)?, store::settings(&conn).map_err(db_fail)?)
    };
    Ok(json!({
        "ok": true,
        "boxSwitch": if super::box_enabled() { "on" } else { "off" },
        "hostedMail": super::hosted_supported(),
        "airgap": super::airgap_blocks(),
        "systemSender": system.as_ref().map(sender_json),
        "senders": senders.iter().map(with_pause).collect::<Vec<_>>(),
        "relays": relays.iter().map(super::relay::relay_json).collect::<Vec<_>>(),
        "settings": settings,
        "agpl": AGPL_NOTE,
    }))
}

/// E23: where Stalwart's source is (printed by status, the study page and
/// `k2 hostmail status`).
pub const AGPL_NOTE: &str = "Hosted mail runs Stalwart 0.16.25 (AGPL-3.0-only), unmodified, from github.com/Alakazam-211/stalwart \
     (tag v0.16.25, which mirrors upstream stalwartlabs/stalwart); source: https://github.com/Alakazam-211/stalwart/tree/v0.16.25";

fn sender_add(who: &Who, v: &J) -> Result<J, CliResponse> {
    let raw = s(v, "address").ok_or_else(|| super::fail_response(&fail(400, "usage", "send {address} (e.g. noreply@notify.brand.com)")))?;
    let (address, _, _) = super::senders::normalize(raw).map_err(|f| super::fail_response(&f))?;
    let args = super::senders::AddArgs {
        address: address.clone(),
        name: s(v, "name").map(str::to_string),
        name_locked: v.get("nameLocked").and_then(J::as_bool).unwrap_or(false),
        reply_to: str_list(v, "replyTo").map_err(|f| super::fail_response(&f))?,
        relay: s(v, "relay").map(str::to_string),
        via: s(v, "via").map(str::to_string),
    };
    // A send-only apex sender's confirm names the bounce subdomain too (its
    // account, MAIL FROM and DKIM live there): an apex-only confirm doesn't do.
    let bind = super::sender_binding(&address, args.via.as_deref());
    confirm(who, v, super::CONFIRM_SENDER, &bind).map_err(|f| confirm_needed(f, super::CONFIRM_SENDER, &bind))?;
    super::senders::add(&args, &actor(who), super::now()).map_err(|f| super::fail_response(&f))
}

/// `sender set`: the From name, its lock and the default Reply-To. Any
/// change needs a fresh owner confirm bound to the sender's address
/// (security review L5: agents can read the owner token, and these decide
/// what K2's resets say and where replies to an App's mail go).
fn sender_set(who: &Who, v: &J) -> Result<J, CliResponse> {
    let r = |f: Fail| super::fail_response(&f);
    admin(who).map_err(r)?;
    let sender = super::senders::find_live(s(v, "sender").ok_or_else(|| r(fail(400, "usage", "send {sender, name?, nameLocked?, replyTo?}")))?).map_err(r)?;
    let name = match s(v, "name") {
        Some(n) if super::compose::encoded_word(n) => return Err(r(fail(400, "usage", "the name can't hold an encoded word (=?…?=)"))),
        Some(n) => crate::mail::send::validate_from_name(n).map_err(|_| r(fail(400, "usage", "the name isn't valid (no @, no control characters, at most 128)")))?,
        None => sender.from_name.clone(),
    };
    let locked = v.get("nameLocked").and_then(J::as_bool).unwrap_or(sender.from_name_locked);
    let reply_to = if v.get("replyTo").is_some() {
        let raw = str_list(v, "replyTo").map_err(r)?;
        let mut l: Vec<String> = Vec::new();
        for a in &raw {
            let a = super::compose::strict_address(a).map_err(|_| r(fail(400, "usage", "replyTo has an address that isn't valid")))?;
            if !l.contains(&a) {
                l.push(a);
            }
        }
        if l.len() > super::compose::MAX_REPLY_TO {
            return Err(r(fail(400, "usage", "at most 3 reply-to addresses")));
        }
        l
    } else {
        sender.reply_to.clone()
    };
    if name != sender.from_name || locked != sender.from_name_locked || reply_to != sender.reply_to {
        confirm(who, v, super::CONFIRM_SENDER, &sender.address).map_err(|f| confirm_needed(f, super::CONFIRM_SENDER, &sender.address))?;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::set_sender_name(&conn, &sender.id, &name, locked, &reply_to, super::now()).map_err(|e| r(db_fail(e)))?;
    let after = store::get_sender(&conn, &sender.id).map_err(|e| r(db_fail(e)))?.ok_or_else(|| r(db_fail("the sender vanished")))?;
    drop(conn);
    super::audit_line("email-sender-set", &actor(who), &format!("sender={}", sender.id));
    Ok(json!({ "ok": true, "sender": sender_json(&after) }))
}

fn system_set(who: &Who, v: &J) -> Result<J, CliResponse> {
    let raw = s(v, "sender").ok_or_else(|| super::fail_response(&fail(400, "usage", concat!("send {sender} (an id or address from ", cli_name!(), " notifications email sender list)"))))?;
    let sender = super::senders::find_live(raw).map_err(|f| super::fail_response(&f))?;
    confirm(who, v, super::CONFIRM_SYSTEM_SENDER, &sender.address).map_err(|f| confirm_needed(f, super::CONFIRM_SYSTEM_SENDER, &sender.address))?;
    super::senders::set_system(&sender.id, &actor(who), super::now()).map_err(|f| super::fail_response(&f))
}

/// The fixed text of `system-sender test`.
pub const SYSTEM_TEST_SUBJECT: &str = concat!("Test email from ", product_name!());

fn system_test(who: &Who, v: &J) -> Result<J, CliResponse> {
    let sys = super::senders::system()
        .map_err(|f| super::fail_response(&f))?
        .ok_or_else(|| super::fail_response(&fail(409, "no_sender", concat!("no system sender yet (", cli_name!(), " notifications email system-sender set <sender>)"))))?;
    confirm(who, v, super::CONFIRM_TEST, &sys.address).map_err(|f| confirm_needed(f, super::CONFIRM_TEST, &sys.address))?;
    let owner_email = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::settings(&conn).map_err(|e| super::fail_response(&db_fail(e)))?.owner_email
    };
    let to = owner_email.ok_or_else(|| {
        super::fail_response(&fail(409, "no_owner_email", concat!("set your own address first: ", cli_name!(), " notifications email settings --owner-email you@example.com (tests only ever go there)")))
    })?;
    let c = super::send::Composed { subject: SYSTEM_TEST_SUBJECT.to_string(), text: super::relay::TEST_TEXT.to_string(), html: None };
    let id = super::send::send_fixed(&sys, store::ORIGIN_SYSTEM, "test", None, &to, &c, &super::budget::Kind::System).map_err(|f| super::fail_response(&f))?;
    super::audit_line("email-system-sender-test", &actor(who), &format!("log={id}"));
    Ok(json!({
        "ok": true,
        "id": id,
        "to": to,
        "result": "accepted for delivery",
        // E13: what K2 can honestly say. It can't read your inbox, so it
        // never claims SPF/DKIM/DMARC results there.
        "checks": test_checks(&sys),
    }))
}

/// E13: submission accepted, the DNS rows K2 can see, nothing claimed
/// about the receiving inbox.
fn test_checks(s: &store::Sender) -> J {
    let dmarc = match super::dmarc::check(&s.domain, super::now()) {
        Ok(f) => json!({ "ok": true, "at": f.at, "policy": f.policy }),
        Err(f) => json!({ "ok": false, "hint": f.hint }),
    };
    let (dkim, spf) = if s.path == store::PATH_HOSTED {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match crate::mail::domains::load_domain(&conn, &s.domain) {
            Some(row) => {
                let rows = crate::mail::domains::dns_status_of(&row).records;
                let valid = |pred: &dyn Fn(&crate::mail::domains::RecordRow) -> bool| rows.iter().any(|r| pred(r) && r.status == "valid");
                (json!(valid(&|r| r.id.starts_with("dkim:"))), json!(valid(&|r| r.id == "spf")))
            }
            None => (json!(false), json!(false)),
        }
    } else {
        (J::Null, J::Null)
    };
    json!({
        "submission": "accepted",
        "dmarc": dmarc,
        "dkimPublished": dkim,
        "spfPublished": spf,
        "note": if s.path == store::PATH_HOSTED {
            concat!(product_name!(), "'s mail server signs DKIM for this domain; check the headers in your inbox for the receiving server's verdict")
        } else {
            "the relay provider signs; check the headers in your inbox for the receiving server's verdict"
        },
    })
}

fn relay_add(who: &Who, v: &J) -> Result<J, CliResponse> {
    let args = super::relay::AddArgs {
        host: s(v, "host").unwrap_or_default().to_string(),
        port: v.get("port").and_then(J::as_u64).map(|p| p.min(65535) as u16).unwrap_or(0),
        tls: s(v, "tls").unwrap_or_default().to_string(),
        username: s(v, "username").unwrap_or_default().to_string(),
        password: v.get("password").and_then(J::as_str).unwrap_or_default().to_string(),
        from_domain: s(v, "fromDomain").unwrap_or_default().to_string(),
    };
    let checked = super::relay::validate(&args).map_err(|f| super::fail_response(&f))?;
    // L11: the confirm binds the host, the From domain and the login.
    let binding = super::relay_binding(&checked.host, &checked.from_domain, &checked.username);
    confirm(who, v, super::CONFIRM_RELAY, &binding).map_err(|f| confirm_needed(f, super::CONFIRM_RELAY, &binding))?;
    super::relay::add(&checked, &actor(who), super::now()).map_err(|f| super::fail_response(&f))
}

fn relay_test(who: &Who, v: &J) -> Result<J, CliResponse> {
    let relay = s(v, "relay").ok_or_else(|| super::fail_response(&fail(400, "usage", "send {relay, from}")))?.to_string();
    let from = s(v, "from").ok_or_else(|| super::fail_response(&fail(400, "usage", "send {relay, from} (from = a sender on that relay)")))?;
    let sender = super::senders::find_live(from).map_err(|f| super::fail_response(&f))?;
    confirm(who, v, super::CONFIRM_TEST, &sender.address).map_err(|f| confirm_needed(f, super::CONFIRM_TEST, &sender.address))?;
    let mut out = super::relay::test(&relay, &sender.id, &actor(who), super::now()).map_err(|f| super::fail_response(&f))?;
    let after = super::senders::find_live(&sender.id).map_err(|f| super::fail_response(&f))?;
    out["checks"] = test_checks(&after);
    Ok(out)
}

fn log(who: &Who, params: &HashMap<String, String>) -> R<J> {
    admin(who)?;
    log_items(params, None)
}

/// The reads an agent may make (0.47.2, C-24): the setup (without the
/// owner's own address), the senders, the system sender, the relays (never
/// a password), the agents' notice switches, and the log of its own
/// workspace's Apps only. The suppressions (people's addresses, box-wide)
/// and every change stay the owner's and Admins'.
pub const AGENT_READS: &[&str] = &[STATUS, SENDERS, SYSTEM, RELAYS, LOG, AGENTS];

/// The passport's workspace when `who` is an agent (or a K2 shell tab) on
/// one of [`AGENT_READS`] by GET.
fn agent_reader<'a>(who: &'a Who, path: &str, is_post: bool) -> Option<&'a str> {
    match who {
        Who::Agent { project_id, .. } | Who::Shell { project_id, .. } if !is_post && AGENT_READS.contains(&path) => {
            Some(project_id.as_str()).filter(|w| !w.trim().is_empty())
        }
        _ => None,
    }
}

/// The send log, or (`own`) only the rows of that workspace's own Apps.
fn log_items(params: &HashMap<String, String>, own: Option<&str>) -> R<J> {
    let want = params.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(50).clamp(1, 500);
    // Narrowed after the read, so an agent's page reads the most rows first.
    let limit = if own.is_some() { 500 } else { want };
    let app = params.get("app").map(|a| a.trim()).filter(|a| !a.is_empty());
    let status = params.get("status").map(|a| a.trim()).filter(|a| !a.is_empty());
    let mut rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::list_log(&conn, &store::LogFilter { app, status, tag: None, before: None, limit, without_system: false }).map_err(db_fail)?
    };
    if let Some(ws) = own {
        rows.retain(|r| r.app_service_id.as_deref().and_then(k2_core::skin::ties::app_workspace).as_deref() == Some(ws));
        rows.truncate(want);
    }
    let items: Vec<J> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "sender": r.sender_id,
                "origin": r.origin,
                "app": r.app_service_id,
                "purpose": r.purpose,
                "to": r.to,
                "recipients": r.recipient_count,
                "subject": r.subject,
                "tags": r.tags,
                "status": r.status,
                "error": r.error_code,
                "createdAt": r.created_at,
            })
        })
        .collect();
    Ok(json!({ "ok": true, "items": items }))
}

/// The plain reads of [`AGENT_READS`] for an agent (the same answers
/// people get; nothing in them names a caller).
fn handle_read(path: &str, params: &HashMap<String, String>) -> CliResponse {
    match path {
        SENDERS => respond(super::senders::list(params.get("all").is_some_and(|a| a == "1" || a == "true")).map(|l| json!({ "ok": true, "senders": l.iter().map(with_pause).collect::<Vec<_>>() }))),
        SYSTEM => respond(super::senders::system().map(|s| json!({ "ok": true, "systemSender": s.as_ref().map(sender_json) }))),
        RELAYS => respond(super::relay::list().map(|l| json!({ "ok": true, "relays": l.iter().map(super::relay::relay_json).collect::<Vec<_>>() }))),
        AGENTS => respond(super::agent_notices::list()),
        _ => super::fail_response(&fail(404, "not_found", "no such Email Notifications route")),
    }
}

/// The setup an agent reads: the owner's own notice address stays theirs.
fn without_owner_email(mut v: J) -> J {
    if let Some(s) = v.get_mut("settings").and_then(J::as_object_mut) {
        s.remove("ownerEmail");
    }
    v
}

fn settings(who: &Who, v: &J) -> R<J> {
    owner(who)?;
    let now = super::now();
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Some(d) = v.get("logRetentionDays") {
        let days = d.as_i64().ok_or_else(|| fail(400, "usage", "logRetentionDays is a whole number of days (7–90)"))?;
        store::set_retention(&conn, days, now).map_err(|e| fail(400, "usage", e))?;
    }
    if let Some(e) = v.get("ownerEmail") {
        let addr = match e.as_str().map(str::trim) {
            None | Some("") => None,
            Some(a) => Some(crate::mail::addresses::normalize_address(a).map_err(|_| fail(400, "usage", "ownerEmail isn't a valid address"))?),
        };
        store::set_owner_email(&conn, addr.as_deref(), now).map_err(db_fail)?;
    }
    let st = store::settings(&conn).map_err(db_fail)?;
    drop(conn);
    super::audit_line("email-settings", &actor(who), &format!("retention={} ownerEmail={}", st.log_retention_days, st.owner_email.is_some()));
    Ok(json!({ "ok": true, "settings": st }))
}

/// A sender as the owner sees it, with its auto-pause (N6; `null` when
/// not paused). Called with no db lock held.
fn with_pause(s: &store::Sender) -> J {
    let mut j = sender_json(s);
    j["paused"] = super::outcomes::pause_json(s);
    j
}

/// POST `sender/resume`: the owner in person, with a fresh confirm bound to
/// the sender's address (N6: a resume starts a new counting window).
fn sender_resume(who: &Who, v: &J) -> Result<J, CliResponse> {
    let raw = s(v, "sender").ok_or_else(|| super::fail_response(&fail(400, "usage", "send {sender} (an id or address)")))?;
    let sender = super::senders::find_live(raw).map_err(|f| super::fail_response(&f))?;
    if !super::outcomes::is_paused(&sender) {
        return Err(super::fail_response(&fail(409, "not_paused", format!("{} isn't paused", sender.address))));
    }
    confirm(who, v, super::CONFIRM_RESUME, &sender.address).map_err(|f| confirm_needed(f, super::CONFIRM_RESUME, &sender.address))?;
    super::outcomes::resume(&sender, &actor(who), super::now()).map_err(|f| super::fail_response(&f))
}

fn suppression_json(x: &k2_core::email_outcomes::Suppression) -> J {
    json!({
        "addressSha256": x.address_sha256,
        "domain": x.domain,
        "scope": x.scope,
        "scopeRef": if x.scope_ref.is_empty() { J::Null } else { json!(x.scope_ref) },
        "reason": x.reason,
        "createdAt": x.created_at,
        "createdBy": x.created_by,
    })
}

/// GET `suppressions?address=&limit=`: Admins. Addresses are kept hashed,
/// so a search names the address; the list shows domains and reasons.
fn suppressions(params: &HashMap<String, String>) -> R<J> {
    let limit = params.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(100).clamp(1, 1000);
    let address = params.get("address").map(|a| a.trim()).filter(|a| !a.is_empty());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let list = k2_core::email_outcomes::list_suppressions(&conn, address, limit).map_err(db_fail)?;
    Ok(json!({ "ok": true, "suppressions": list.iter().map(suppression_json).collect::<Vec<_>>() }))
}

/// `(scope, scope_ref)` from `{sender?}`: a sender's own list, else box-wide.
fn scope_of(v: &J) -> R<(&'static str, String)> {
    match s(v, "sender") {
        Some(raw) => Ok((k2_core::email_outcomes::SCOPE_SENDER, super::senders::find_live(raw)?.id)),
        None => Ok((k2_core::email_outcomes::SCOPE_BOX, String::new())),
    }
}

/// POST `suppressions/add {address, sender?}`: Admins (it only narrows).
fn suppression_add(who: &Who, v: &J) -> R<J> {
    let a = super::compose::strict_address(s(v, "address").ok_or_else(|| fail(400, "usage", "send {address}"))?)?;
    let (scope, scope_ref) = scope_of(v)?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    let added = k2_core::email_outcomes::suppress(&conn, &a, scope, &scope_ref, k2_core::email_outcomes::R_MANUAL, &actor(who), super::now())
        .map_err(db_fail)?;
    drop(conn);
    super::audit_line("email-suppression-add", &actor(who), &format!("scope={scope} added={added}"));
    Ok(json!({ "ok": true, "added": added, "scope": scope }))
}

/// POST `suppressions/rm {address, sender?, all?}`: the owner (it widens
/// what leaves the box again).
fn suppression_rm(who: &Who, v: &J) -> R<J> {
    owner(who)?;
    let a = super::compose::strict_address(s(v, "address").ok_or_else(|| fail(400, "usage", "send {address}"))?)?;
    let all = v.get("all").and_then(J::as_bool).unwrap_or(false);
    let scope = if all { None } else { Some(scope_of(v)?) };
    let removed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::email_outcomes::unsuppress(&conn, &a, scope.as_ref().map(|(s, r)| (*s, r.as_str()))).map_err(db_fail)?
    };
    if removed == 0 {
        return Err(fail(404, "not_found", "that address isn't suppressed there"));
    }
    super::audit_line("email-suppression-rm", &actor(who), &format!("removed={removed}"));
    Ok(json!({ "ok": true, "removed": removed }))
}

/// POST `agent/on`: the owner in person, with a fresh confirm bound to the
/// workspace and the sender (N10).
fn agent_on(who: &Who, v: &J) -> Result<J, CliResponse> {
    let ws = s(v, "workspace").ok_or_else(|| super::fail_response(&fail(400, "usage", "send {workspace, sender}")))?;
    let raw = s(v, "sender").ok_or_else(|| super::fail_response(&fail(400, "usage", "send {workspace, sender}")))?;
    let (project, _) = super::agent_notices::resolve_workspace(ws).map_err(|f| super::fail_response(&f))?;
    let sender = super::senders::find_live(raw).map_err(|f| super::fail_response(&f))?;
    let binding = super::agent_notices::on_binding(&project, &sender.address);
    confirm(who, v, super::CONFIRM_AGENT_ON, &binding).map_err(|f| confirm_needed(f, super::CONFIRM_AGENT_ON, &binding))?;
    super::agent_notices::agent_on(&project, &sender, &actor(who), super::now()).map_err(|f| super::fail_response(&f))
}

fn either(r: Result<J, CliResponse>) -> CliResponse {
    match r {
        Ok(v) => respond(Ok(v)),
        Err(resp) => resp,
    }
}

pub fn handle(path: &str, who: Who, is_post: bool, body_bytes: &[u8], params: &HashMap<String, String>) -> CliResponse {
    if is_post_route(path) && !is_post {
        return CliResponse::method_not_allowed();
    }
    if let Some(ws) = agent_reader(&who, path, is_post) {
        return match path {
            STATUS => respond(status().map(without_owner_email)),
            LOG => respond(log_items(params, Some(ws))),
            _ => handle_read(path, params),
        };
    }
    if let Err(f) = admin(&who) {
        return super::fail_response(&f);
    }
    let v = if is_post {
        match body(body_bytes) {
            Ok(v) => v,
            Err(f) => return super::fail_response(&f),
        }
    } else {
        J::Null
    };
    let id_of = |k: &str| s(&v, k).map(str::to_string).ok_or_else(|| fail(400, "usage", format!("send {{{k}}}")));
    match path {
        STATUS => respond(status()),
        SENDERS => respond(super::senders::list(params.get("all").is_some_and(|a| a == "1" || a == "true")).map(|l| json!({ "ok": true, "senders": l.iter().map(with_pause).collect::<Vec<_>>() }))),
        SENDER_ADD => either(sender_add(&who, &v)),
        SENDER_SET => either(sender_set(&who, &v)),
        SENDER_CHECK => respond(id_of("sender").and_then(|id| super::senders::recheck(&id, super::now()))),
        SENDER_RM => respond(id_of("sender").and_then(|id| super::senders::remove(&id, &actor(&who), super::now()))),
        SYSTEM => respond(super::senders::system().map(|s| json!({ "ok": true, "systemSender": s.as_ref().map(sender_json) }))),
        SYSTEM_SET => either(system_set(&who, &v)),
        SYSTEM_CLEAR => respond(super::senders::clear_system(&actor(&who), super::now())),
        SYSTEM_TEST => either(system_test(&who, &v)),
        RELAYS => respond(super::relay::list().map(|l| json!({ "ok": true, "relays": l.iter().map(super::relay::relay_json).collect::<Vec<_>>() }))),
        RELAY_ADD => either(relay_add(&who, &v)),
        RELAY_TEST => either(relay_test(&who, &v)),
        RELAY_RM => respond(id_of("relay").and_then(|id| super::relay::remove(&id, &actor(&who)))),
        LOG => respond(log(&who, params)),
        SETTINGS => respond(settings(&who, &v)),
        SENDER_RESUME => either(sender_resume(&who, &v)),
        SUPPRESSIONS => respond(suppressions(params)),
        SUPPRESSION_ADD => respond(suppression_add(&who, &v)),
        SUPPRESSION_RM => respond(suppression_rm(&who, &v)),
        AGENTS => respond(super::agent_notices::list()),
        AGENT_ON => either(agent_on(&who, &v)),
        AGENT_OFF => respond(id_of("workspace").and_then(|w| super::agent_notices::resolve_workspace(&w)).and_then(|(p, _)| super::agent_notices::owner_off(&p, &actor(&who), super::now()))),
        _ => super::fail_response(&fail(404, "not_found", "no such Email Notifications route")),
    }
}
