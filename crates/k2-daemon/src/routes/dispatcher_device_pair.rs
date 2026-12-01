//! The dispatcher's phone pairing pieces (0.46.20): the `/cli/auth/device*`
//! caller and audit row, remote desktop's "same machine" rule, the owner
//! token's own check before a pairing code, the audited
//! `POST /cli/users/set-disabled`, `POST /cli/auth/device/keep`, and the
//! check before the owner token removes a phone on the review list.
//!
//! A child of the dispatcher (`#[path]`), so it uses the dispatcher's own
//! helpers; the dispatcher keeps one-line calls.

use super::{client_ip_for, Ingress};
use crate::cli_response::CliResponse;
use crate::routes::http;
use tokio::net::TcpStream;

/// phone-web-off: the caller of a `/cli/auth/device*` route, from the token
/// only: the owner token, or a live Connect login (with whether its role is
/// Owner). Everything else (no token, an agent passport, an App pass, an
/// API key) is `None`.
pub(super) fn device_caller(
    query: &str,
    owner_token: &str,
) -> Option<crate::connect_device_routes::Caller> {
    use crate::connect_device_routes::Caller;
    let tok = http::extract_token(query).filter(|t| !t.is_empty())?;
    if http::ct_eq_token(tok, owner_token) {
        return Some(Caller::OwnerToken);
    }
    // Review L3: anything not shaped like a session token never reaches the
    // session store (or its lock).
    if !k2_core::connect_users::looks_like_session_token(tok) {
        return None;
    }
    let username = k2_core::connect_users::validate_session(tok)?;
    let role = k2_core::connect_users::role_for_user(&username)?;
    Some(Caller::Login {
        owner_role: k2_core::connect_users::can_change_roles(role),
        username,
    })
}

/// One `device-pair-code` / `device-pair` / `device-revoke` audit row.
pub(super) fn device_audit(
    event: &str,
    user: &str,
    outcome: &str,
    ingress: Ingress,
    ip: &str,
    web: bool,
    actor: Option<&str>,
) {
    let mut ev = k2_core::auth_audit::AuditEvent::new(
        event,
        user,
        outcome,
        ingress.as_str(),
        ip,
        if web { "web" } else { "api" },
    );
    if let Some(a) = actor {
        ev = ev.with_actor(a);
    }
    k2_core::auth_audit::record(&ev);
}

impl Ingress {
    /// 0.46.20, remote desktop's "same machine": a request whose socket is
    /// loopback is this computer whatever proxy headers it sends. No proxy
    /// of ours reaches the main listener from loopback (the Connect tunnel
    /// has its own listener, `Tunnel`), so an `X-Forwarded-For` there names
    /// nothing we can trust.
    pub fn for_desktop(self, peer: Option<std::net::IpAddr>) -> Self {
        if self == Ingress::Lan && peer.is_some_and(|ip| ip.is_loopback()) {
            Ingress::Loopback
        } else {
            self
        }
    }
}

/// `POST /cli/auth/device/pair-code` with the owner token (0.46.20): the
/// owner token pairs the owner's own login only after this computer's own
/// user check: Touch ID or the Mac's password right here, or a token from
/// it (an owner login's password on a Linux server). Any other caller:
/// `Ok` (its own checks ran before).
pub(super) async fn owner_pair_check(
    caller: &crate::connect_device_routes::Caller,
    target: &str,
    confirm_token: Option<String>,
) -> Result<(), CliResponse> {
    if *caller != crate::connect_device_routes::Caller::OwnerToken {
        return Ok(());
    }
    let (binding_user, token) = (target.to_string(), confirm_token);
    tokio::task::spawn_blocking(move || {
        crate::connect_users_routes::owner_login_gate("pair", &binding_user, token.as_deref())
    })
    .await
    .unwrap_or_else(|e| Err(CliResponse::internal_error(format!("worker join: {e}"))))
}

/// `POST /cli/users/set-disabled` past the manage gate (0.46.20): turning
/// an Owner or Admin login back on with the owner token runs this
/// computer's own user check (up to two minutes on a prompt): off the
/// accept loop, and audited.
pub(super) async fn set_disabled_audited(
    actor_role: k2_core::connect_users::Role,
    query: &str,
    owner_token: &str,
    ingress: Ingress,
    web_client_header: bool,
    body_bytes: Vec<u8>,
) -> CliResponse {
    let by_owner_token = http::token_is_owner(query, owner_token);
    let actor_for_audit = if by_owner_token {
        "owner-token".to_string()
    } else {
        http::extract_token(query)
            .and_then(k2_core::connect_users::validate_session)
            .map(|u| format!("user:{u}"))
            .unwrap_or_else(|| "-".to_string())
    };
    let target_for_audit = crate::connect_users_routes::login_body_username(&body_bytes);
    let turning_on = serde_json::from_slice::<serde_json::Value>(&body_bytes)
        .ok()
        .and_then(|v| v.get("disabled").and_then(serde_json::Value::as_bool))
        .map(|d| !d);
    let r = tokio::task::spawn_blocking(move || {
        crate::connect_users_routes::handle_set_disabled_as(actor_role, by_owner_token, &body_bytes)
    })
    .await
    .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    let outcome = if r.status.starts_with("200") {
        match turning_on {
            Some(true) => "enabled".to_string(),
            _ => "disabled".to_string(),
        }
    } else {
        format!(
            "rejected:{}",
            r.status.split_whitespace().next().unwrap_or("?")
        )
    };
    k2_core::auth_audit::record(
        &k2_core::auth_audit::AuditEvent::new(
            "set-disabled",
            &target_for_audit,
            outcome,
            ingress.as_str(),
            "-",
            if web_client_header { "web" } else { "api" },
        )
        .with_actor(&actor_for_audit),
    );
    r
}

/// `POST /cli/auth/device/keep {id, confirmToken?}` (0.46.20): the owner
/// token keeps a phone paired from the owner token without the check,
/// after this computer's own user check (`keep:<id>`). Anyone else (a
/// login, an agent passport, an App pass) is refused. Audited, refusals
/// included. `false`: refused as not a POST, and the connection is done.
pub(super) async fn keep(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    query: &str,
    owner_token: &str,
    ingress: Ingress,
    web_client_header: bool,
) -> bool {
    if !http::require_post(&mut *stream, buf, is_post).await {
        return false;
    }
    let body_bytes = http::read_post_body(&mut *stream, buf).await;
    let ip = client_ip_for(ingress, stream)
        .map(|i| i.to_string())
        .unwrap_or_else(|| "-".to_string());
    let caller = device_caller(query, owner_token);
    let actor = caller
        .as_ref()
        .map(|c| c.actor())
        .unwrap_or_else(|| "not-owner".to_string());
    let (r, kept_for, target) = if caller != Some(crate::connect_device_routes::Caller::OwnerToken)
    {
        (
            crate::connect_device_routes::keep_owner_only(),
            None,
            String::new(),
        )
    } else {
        tokio::task::spawn_blocking(move || {
            let Some((id, token)) = crate::connect_device_routes::id_and_token(&body_bytes) else {
                return (
                    crate::connect_device_routes::handle_keep(&body_bytes).0,
                    None,
                    String::new(),
                );
            };
            if let Err(r) =
                crate::connect_users_routes::owner_login_gate("keep", &id, token.as_deref())
            {
                return (r, None, id);
            }
            let (r, user) = crate::connect_device_routes::handle_keep(&body_bytes);
            (r, user, id)
        })
        .await
        .unwrap_or_else(|e| {
            (
                CliResponse::internal_error(format!("worker join: {e}")),
                None,
                String::new(),
            )
        })
    };
    let outcome = if kept_for.is_some() {
        "ok".to_string()
    } else {
        format!(
            "refused:{}",
            r.status.split_whitespace().next().unwrap_or("?")
        )
    };
    let who = kept_for.clone().unwrap_or(target);
    device_audit(
        "device-keep",
        &who,
        &outcome,
        ingress,
        &ip,
        web_client_header,
        Some(&actor),
    );
    http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
    true
}

/// `POST /cli/auth/device/revoke` (0.46.20; blocking): with the owner
/// token, a phone on the review list (kept automatically, or waiting for
/// Keep) is removed only after this computer's own user check. `Some`:
/// the refusal.
pub(super) fn review_remove_check(
    caller: &crate::connect_device_routes::Caller,
    body_bytes: &[u8],
) -> Option<CliResponse> {
    if *caller == crate::connect_device_routes::Caller::OwnerToken {
        if let Some((id, token)) = crate::connect_device_routes::id_and_token(body_bytes) {
            if k2_core::connect_users::device_session_in_review(&id) {
                if let Err(r) =
                    crate::connect_users_routes::owner_login_gate("remove", &id, token.as_deref())
                {
                    return Some(r);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.46.20 (M1): for remote desktop, a loopback socket is this computer
    /// whatever proxy headers it sends (they reclassify it Lan for logins);
    /// a LAN peer stays Lan and the tunnel stays the tunnel.
    #[test]
    fn a_loopback_socket_is_this_computer_for_remote_desktop() {
        let loopback = Some(std::net::IpAddr::from([127, 0, 0, 1]));
        let lan = Some(std::net::IpAddr::from([192, 168, 1, 20]));
        let proxied = Ingress::Loopback.reclassify_proxied(
            "GET /cli/desktop/ticket HTTP/1.1\r\nX-Forwarded-For: 203.0.113.9\r\n\r\n",
        );
        assert_eq!(proxied, Ingress::Lan, "logins still count it as Lan");
        assert_eq!(proxied.for_desktop(loopback), Ingress::Loopback);
        assert_eq!(Ingress::Lan.for_desktop(lan), Ingress::Lan);
        assert_eq!(Ingress::Loopback.for_desktop(loopback), Ingress::Loopback);
    }

    /// 0.46.20 (M1): a request through the tunnel is never this computer for
    /// remote desktop, even though the tunnel's own listener sees its local
    /// relay client as a loopback socket peer.
    #[test]
    fn a_tunnel_request_is_never_this_computer_for_remote_desktop() {
        use super::super::TlsOrigin;
        let peers = [
            Some(std::net::IpAddr::from([127, 0, 0, 1])),
            Some(std::net::IpAddr::from(std::net::Ipv6Addr::LOCALHOST)),
            Some(std::net::IpAddr::from([192, 168, 1, 20])),
            None,
        ];
        for tls in [TlsOrigin::Daemon, TlsOrigin::Upstream] {
            let tunnel = Ingress::Tunnel { tls };
            for peer in peers {
                assert_eq!(
                    tunnel.for_desktop(peer),
                    tunnel,
                    "the tunnel stays the tunnel ({tls:?}, peer {peer:?})"
                );
            }
        }
    }
}
