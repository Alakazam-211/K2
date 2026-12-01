//! Password reset links for this server's logins (0.46.20;
//! [`k2_core::login_reset_links`] keeps them).
//!
//! - `POST /cli/users/reset-link` `{username, confirmToken?, confirmPassword?}`
//!   → `{ok, username, link, expiresAt, cancelled}`. A person makes it: the
//!   owner token (this computer's own user check first, `reset-link:<login>`,
//!   the same check as setting an owner login's password), or an Owner or
//!   Admin login that types its own password again (`confirmPassword`).
//!   Agents (a passport), App passes and API keys are refused. An Owner
//!   makes one for an Admin, Member or Voice & Chat only login; an Admin
//!   only for a Member or Voice & Chat only login; never for an Owner. The
//!   link is shown once, on the server's own sign-in address only.
//! - `GET /cli/auth/password/link`: the page the link opens (bundled bytes;
//!   the token rides the `#fragment`, so the request carries none).
//! - `POST /cli/auth/password/link/use` `{token, password}` (public): the
//!   person sets a new password. The link works once and for 30 minutes;
//!   the maker's right to make it is checked again; every session and
//!   paired phone of the login is signed out; both sides are in the auth
//!   audit; the login gets a notice.

use chrono::Utc;
use k2_core::connect_users::{self as cu, Role};
use k2_core::login_reset_links::{self as links, Taken};
use serde::Deserialize;

use crate::cli_response::CliResponse;
use crate::compute_routes::Who;

pub const MAKE: &str = "/cli/users/reset-link";
pub const PAGE: &str = "/cli/auth/password/link";
pub const USE: &str = "/cli/auth/password/link/use";
/// The page the link opens.
pub const PAGE_HTML: &str = include_str!("login_reset_page.html");

/// The login's notice when a link was used.
pub const USED_NOTICE_TITLE: &str = "Your password was changed with a reset link";

pub fn is_route(p: &str) -> bool {
    matches!(p, MAKE | PAGE | USE)
}

fn refusal(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "error": { "code": code, "hint": hint.into() } }).to_string(),
    }
}

/// Who made a link, as the audit and the store name it, and its role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Maker {
    pub label: String,
    pub role: Role,
    /// A login maker (types its password again); `None` for the owner token.
    pub login: Option<String>,
}

/// The maker from the credential: the owner token or an Owner/Admin
/// login. Anything else (an agent's passport, a K2 shell, an App pass, an
/// API key, nothing) is refused.
pub fn maker_of(who: &Who) -> Result<Maker, CliResponse> {
    match who {
        Who::Owner => Ok(Maker { label: "owner-token".into(), role: Role::Owner, login: None }),
        Who::Login { username, role } if matches!(role, Role::Owner | Role::Admin) => {
            Ok(Maker { label: format!("user:{username}"), role: *role, login: Some(username.clone()) })
        }
        Who::Login { .. } => Err(refusal("403 Forbidden", "role_required", "a reset link is made by an Owner or an Admin")),
        Who::Agent { .. } | Who::Shell { .. } => Err(refusal(
            "403 Forbidden",
            "person_only",
            "a reset link is made by a person (an Owner or Admin signed in, or the owner at this computer), never from inside K2. Agents: don't; tell your owner.",
        )),
        Who::Wrong | Who::Invalid => Err(CliResponse::forbidden()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MakeReq {
    username: String,
    #[serde(default)]
    confirm_token: Option<String>,
    #[serde(default)]
    confirm_password: Option<String>,
}

/// The server's own sign-in address as an origin (`https://<host>`): the
/// address `GET /` on the tunnel sends people to (our brand's sign-in edge,
/// or a partner box's own host). `None` without a tunnel label or with
/// air-gap on.
pub fn sign_in_origin() -> Option<String> {
    if k2_core::airgap::enabled() {
        return None;
    }
    let cfg = k2_core::tunnel::config::load().ok()?;
    let loc = crate::routes::dispatcher::tunnel_root_location_for(k2_core::brand::IS_OURS, &cfg.subdomain, &|label| {
        k2_core::tunnel::names::primary_host(&cfg, label)
    })?;
    origin_of(&loc)
}

/// `https://host[:port]` from an absolute https URL.
pub fn origin_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty() && !host.contains('@')).then(|| format!("https://{host}"))
}

/// The link for a token on an origin.
pub fn link_for(origin: &str, token: &str) -> String {
    format!("{origin}{PAGE}#{token}")
}

/// `POST /cli/users/reset-link`, after [`maker_of`]. `origin`: where the
/// link points ([`sign_in_origin`]). Blocking (the owner's check may show
/// this computer's prompt; a login's password is hashed).
pub fn handle_make(maker: &Maker, body: &[u8], origin: Option<&str>, ingress: &str) -> CliResponse {
    let req: MakeReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let target = match cu::normalize_username(&req.username) {
        Ok(u) => u,
        Err(e) => return CliResponse::bad_request(e),
    };
    let audit = |outcome: &str, detail: serde_json::Value| {
        let ev = k2_core::auth_audit::AuditEvent::new("reset-link-made", &target, outcome.to_string(), ingress.to_string(), "-", "api").with_actor(&maker.label);
        if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
            k2_core::log_debug!("[reset-link] WARN audit: {e}");
        }
    };
    let Some(target_role) = cu::role_for_user(&target) else {
        return refusal("404 Not Found", "no_such_login", format!("no login named {target}"));
    };
    if cu::list_users().unwrap_or_default().iter().any(|u| u.username == target && u.disabled) {
        audit("refused:login_disabled", serde_json::json!({}));
        return refusal("409 Conflict", "login_disabled", format!("{target} is turned off: turn it on first (k2 users set-disabled), then make the link"));
    }
    if !links::may_make(maker.role, target_role) {
        audit("refused:not_allowed", serde_json::json!({ "makerRole": maker.role.as_wire(), "targetRole": target_role.as_wire() }));
        return refusal("403 Forbidden", "not_allowed", links::refusal(maker.role, target_role));
    }
    // The maker's presence: this computer's own check for the owner token,
    // the login's own password for a login.
    match &maker.login {
        None => {
            if let Err(r) = crate::connect_users_routes::owner_login_gate("reset-link", &target, req.confirm_token.as_deref()) {
                return r;
            }
        }
        Some(login) => {
            let pw = req.confirm_password.as_deref().unwrap_or("");
            if pw.is_empty() {
                return refusal("403 Forbidden", "confirm_required", "type your own password again (confirmPassword) to make a reset link");
            }
            match cu::check_and_record(login, pw) {
                cu::LoginOutcome::Ok => {}
                cu::LoginOutcome::LockedOut => return refusal("429 Too Many Requests", "confirm_locked", "this login is locked for now"),
                cu::LoginOutcome::BadCreds => {
                    audit("refused:confirm_failed", serde_json::json!({}));
                    return refusal("403 Forbidden", "confirm_failed", "that isn't your password");
                }
            }
        }
    }
    let Some(origin) = origin else {
        audit("refused:no_sign_in_address", serde_json::json!({}));
        return refusal(
            "409 Conflict",
            "no_sign_in_address",
            "this server has no sign-in address for a link (no tunnel, or air-gap is on); reset the password instead (k2 users set-password)",
        );
    };
    let made = match links::make(&target, &maker.label, maker.role, Utc::now()) {
        Ok(m) => m,
        Err(e) => return CliResponse::internal_error(e),
    };
    audit("ok", serde_json::json!({ "expiresAt": made.expires_at.to_rfc3339(), "cancelled": made.cancelled, "makerRole": maker.role.as_wire() }));
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "username": target,
            "link": link_for(origin, &made.token),
            "expiresAt": made.expires_at.to_rfc3339(),
            "cancelled": made.cancelled,
            "minutes": links::TTL_MINUTES,
        })
        .to_string(),
    )
}

#[derive(Deserialize)]
struct UseReq {
    token: String,
    password: String,
}

/// The maker's role now: the owner token is always an Owner; a login must
/// still exist and be enabled (its role may have changed since).
fn maker_role_now(maker: &str) -> Option<Role> {
    if maker == "owner-token" {
        return Some(Role::Owner);
    }
    let login = maker.strip_prefix("user:")?;
    cu::list_users().ok()?.into_iter().find(|u| u.username == login && !u.disabled).map(|u| u.role)
}

/// `POST /cli/auth/password/link/use`. `notice(title, body, logins)` files
/// the login's notice. A refused link is a 401 (the caller sleeps on it and
/// counts it against the reset door).
pub fn handle_use(body: &[u8], ingress: &str, notices: &dyn crate::reset_notice::Notices) -> CliResponse {
    let req: UseReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(_) => return CliResponse::bad_request("send {token, password}"),
    };
    // The password rules first, so a password they refuse doesn't use the
    // link up.
    if let Err(e) = cu::validate_password(&req.password, &cu::get_policy()) {
        return refusal("400 Bad Request", "password_rules", e);
    }
    const INVALID: &str = "This link was already used, was replaced by a newer one, or has expired. Ask for a new one.";
    let link = match links::take(&req.token, Utc::now()) {
        Ok(Taken::Live(l)) => l,
        Ok(Taken::Expired(l)) => {
            used_audit(&l, "refused:expired", ingress);
            return refusal("401 Unauthorized", "link_invalid", INVALID);
        }
        Ok(Taken::Unknown) => return refusal("401 Unauthorized", "link_invalid", INVALID),
        Err(e) => return CliResponse::internal_error(e),
    };
    let Some(maker_role) = maker_role_now(&link.maker) else {
        used_audit(&link, "refused:maker_gone", ingress);
        return refusal("401 Unauthorized", "link_invalid", INVALID);
    };
    const NOT_NOW: &str = "this login can't be reset with a link now (its role changed or it was turned off since the link was made); ask for a new one";
    // The login's phones before the reset ends their sessions (and with
    // them their push rows), so the notice still reaches them.
    let phones = notices.phones(&link.login);
    match cu::reset_password_vouched(&link.login, &req.password, false, |r, disabled| !disabled && links::may_make(maker_role, r), NOT_NOW) {
        Ok(ended) => {
            used_audit(&link, "ok", ingress);
            let when = Utc::now().format("%Y-%m-%d %H:%M UTC");
            let by = link.maker.strip_prefix("user:").map(|u| format!("login {u}")).unwrap_or_else(|| "the server's owner".to_string());
            let body = format!(
                "The password of your login {} was changed with a reset link made by {by} ({when}). Every session and paired phone of {} was signed out. If you didn't do this, tell the people who run this server.",
                link.login, link.login
            );
            notices.file(USED_NOTICE_TITLE, &body, &link.login, phones);
            CliResponse::ok_json(serde_json::json!({ "ok": true, "username": link.login, "sessionsEnded": ended }).to_string())
        }
        Err(e) if e == NOT_NOW => {
            used_audit(&link, "refused:role_changed", ingress);
            refusal("401 Unauthorized", "link_invalid", INVALID)
        }
        Err(e) => {
            used_audit(&link, "refused:error", ingress);
            refusal("400 Bad Request", "password_rules", e)
        }
    }
}

/// One audit row naming both sides: the login (user) and the maker (actor).
fn used_audit(l: &links::Link, outcome: &str, ingress: &str) {
    let ev = k2_core::auth_audit::AuditEvent::new("reset-link-used", &l.login, outcome.to_string(), ingress.to_string(), "-", "web").with_actor(&l.maker);
    let detail = serde_json::json!({ "makerRole": l.maker_role, "madeAt": l.created_at.to_rfc3339() });
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        k2_core::log_debug!("[reset-link] WARN audit: {e}");
    }
}

/// The three routes on the TCP dispatcher. `admit`: the reset door's
/// budget (`None`: over it); `failed`: count a refused link against the
/// anonymous ceiling. Always answers; `true` (the socket closes).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve_tcp(
    admit: &(dyn Fn() -> Option<bool> + Send + Sync),
    failed: &(dyn Fn() + Send + Sync),
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
    ingress: &str,
) -> bool {
    use crate::routes::http::{read_post_body, require_post, send_login_rate_limited, send_response};
    use tokio::io::AsyncReadExt;
    if path == PAGE {
        let _ = stream.read(buf).await;
        if is_post {
            let r = CliResponse::method_not_allowed();
            send_response(stream, r.status, r.content_type, &r.body).await;
        } else {
            send_response(stream, "200 OK", "text/html; charset=utf-8", PAGE_HTML).await;
        }
        return true;
    }
    if !require_post(stream, buf, is_post).await {
        return true;
    }
    let body = read_post_body(stream, buf).await;
    let ingress = ingress.to_string();
    let r = if path == USE {
        let Some(anonymous) = admit() else {
            send_login_rate_limited(stream).await;
            return true;
        };
        let r = tokio::task::spawn_blocking(move || handle_use(&body, &ingress, &crate::reset_notice::Real))
            .await
            .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
        if r.status.starts_with("401") {
            if anonymous {
                failed();
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        r
    } else {
        match maker_of(&crate::compute_routes::who_from_tcp(query, bearer, owner_token)) {
            Err(r) => r,
            Ok(maker) => {
                let r = tokio::task::spawn_blocking(move || handle_make(&maker, &body, sign_in_origin().as_deref(), &ingress))
                    .await
                    .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
                if r.body.contains("\"confirm_failed\"") {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                r
            }
        }
    };
    send_response(stream, r.status, r.content_type, &r.body).await;
    true
}

#[cfg(test)]
#[path = "login_reset_routes_tests.rs"]
mod tests;
