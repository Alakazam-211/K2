//! Route bodies for the tunnel-identity path (0.45.2): `POST
//! /cli/tunnel/config` (a write that changes the subdomain or token),
//! `POST /cli/tunnel/switch`, and `POST /cli/tunnel/release` (release or
//! forget). Each moves every subdomain-bound component through
//! `k2_core::tunnel::identity` and then tells every client
//! (`tunnel_status_changed` + `tunnel_identity_changed`).
//!
//! Blocking work (frpc spawn, cert broker, `block_on` inside the listener
//! ensure hook) runs on the blocking pool: the ensure hook must not run on
//! a runtime worker.

use k2_core::tunnel::identity::{self, IdentityChangeReport, SwitchRequest};
use k2_core::tunnel::unpair::ReleaseMode;
use k2_core::tunnel::{FrpcBinary, TunnelConfigUpdate};

use crate::cli::CliResponse;
use crate::session_events::{emit, SessionEvent};

/// Tell every client the tunnel moved. Always both events: older clients
/// only know `tunnel_status_changed`.
pub fn emit_identity_events(report: &IdentityChangeReport) {
    let _ = emit(SessionEvent::TunnelStatusChanged {
        running: report.status.running,
        public_url: report.status.public_url.clone(),
    });
    let _ = emit(SessionEvent::TunnelIdentityChanged {
        previous_subdomain: report.previous_subdomain.clone(),
        subdomain: report.subdomain.clone(),
        public_url: report.subdomain.as_deref().and_then(identity_public_url),
        running: report.status.running,
        ok: report.ok,
    });
    // A completed move to a new name: tell paired peers now (signed address
    // notice) instead of waiting for the next sweep.
    if report.ok && report.subdomain.is_some() {
        crate::federation_address::kick();
    }
}

/// The public URL a move reports for the new subdomain `sub`: under the
/// zone this box is served in (`tunnel::own_names`: the held list's, so a
/// K5 box that kept k2.dev says `https://<sub>.k2.dev`, as
/// `tunnel_status_changed` beside it does), else the build's.
fn identity_public_url(sub: &str) -> Option<String> {
    k2_core::tunnel::own_names::primary(sub).map(|h| format!("https://{h}"))
}

/// 409 with the named code when the move was refused because this box's
/// names come only from the control plane (step A2b, nothing written);
/// any other error is the route's 400, as before. 409 is a refusal to
/// both CLIs (exit 3), never a usage error.
fn refused(e: String) -> CliResponse {
    if e != identity::MANAGED_BY_PROVIDER {
        return CliResponse::bad_request(e);
    }
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": e, "hint": identity::MANAGED_BY_PROVIDER_HINT },
        })
        .to_string(),
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// `POST /cli/tunnel/config`: persist the update; when the subdomain,
/// token or E2E flag changed, move the daemon to the new identity (a
/// running tunnel restarts under it). Body = the redacted view, plus
/// `identityChange` (the step report) when the identity changed.
pub async fn handle_config_post(upd: TunnelConfigUpdate, daemon_port: u16) -> CliResponse {
    let result = tokio::task::spawn_blocking(move || {
        identity::apply_config(upd, daemon_port, &FrpcBinary::Auto)
    })
    .await
    .unwrap_or_else(|e| Err(format!("worker join: {e}")));
    match result {
        Ok((view, report)) => {
            let mut v = serde_json::to_value(&view)
                .unwrap_or_else(|_| serde_json::json!({}));
            if let Some(report) = report {
                emit_identity_events(&report);
                if let Some(obj) = v.as_object_mut() {
                    obj.insert(
                        "identityChange".to_string(),
                        serde_json::to_value(&report).unwrap_or(serde_json::Value::Null),
                    );
                }
            }
            CliResponse::ok_json(v.to_string())
        }
        Err(e) => refused(e),
    }
}

/// The owner-only tunnel POSTs that share one dispatcher arm, after its
/// method and owner gates: read the body, answer, and say whether the
/// connection must close (a refused oversized body was not read whole).
/// The switch reads its body as before. The zone certificate's import reads
/// at most [`crate::tunnel_zone_certs::MAX_BODY`] bytes and refuses more
/// unread (413 `body_too_large`, audited); the CSR and the import run on
/// the blocking pool (they read the box key and the vault).
pub async fn serve_owner_post(
    path: &str,
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    daemon_port: u16,
    ingress: &str,
) -> bool {
    use crate::routes::http;
    let zone_cert = path == crate::tunnel_zone_certs::CSR_ROUTE || path == crate::tunnel_zone_certs::IMPORT_ROUTE;
    let body = if path == crate::tunnel_zone_certs::IMPORT_ROUTE {
        match http::read_post_body_capped(stream, buf, crate::tunnel_zone_certs::MAX_BODY).await {
            Ok(b) => b,
            Err(refused) => {
                let r = crate::tunnel_zone_certs::body_too_large();
                crate::tunnel_zone_certs::audit_import(ingress, "-", "refused body_too_large");
                http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
                return true;
            }
        }
    } else {
        http::read_post_body(stream, buf).await
    };
    let resp = if zone_cert {
        let (path, ingress) = (path.to_string(), ingress.to_string());
        tokio::task::spawn_blocking(move || crate::tunnel_zone_certs::handle(&path, &body, &ingress))
            .await
            .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")))
    } else {
        handle_switch(&body, daemon_port).await
    };
    http::send_response(stream, resp.status, resp.content_type, &resp.body).await;
    false
}

/// `POST /cli/tunnel/switch` (JSON [`SwitchRequest`]): bind another
/// subdomain and move everything to it; a failed step rolls back to the
/// old name. 200 with the step report either way (`ok`, `rolledBack`,
/// `error`); 400 only for bad input, 409 `names_managed_by_provider` on a
/// box managed by its provider (nothing changed either way).
pub async fn handle_switch(body: &[u8], daemon_port: u16) -> CliResponse {
    let req: SwitchRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let result = tokio::task::spawn_blocking(move || {
        identity::switch_subdomain(req, daemon_port, &FrpcBinary::Auto)
    })
    .await
    .unwrap_or_else(|e| Err(format!("worker join: {e}")));
    match result {
        Ok(report) => {
            k2_core::log_debug!(
                "[tunnel] switch {:?} → {:?}: ok={} rolledBack={} error={:?}",
                report.previous_subdomain,
                report.subdomain,
                report.ok,
                report.rolled_back,
                report.error
            );
            emit_identity_events(&report);
            CliResponse::ok_json(to_json(&report))
        }
        Err(e) => refused(e),
    }
}

/// `POST /cli/tunnel/release?confirm=1[&mode=forget]`: release (report
/// upstream only when this device is the holder) or forget locally, then
/// move the daemon off the name (listener, renewer, routes). Body = the
/// release report plus `identityChange`.
pub async fn handle_release(mode: ReleaseMode, daemon_port: u16) -> CliResponse {
    let result = tokio::task::spawn_blocking(move || {
        identity::release(mode, daemon_port, &FrpcBinary::Auto)
    })
    .await
    .unwrap_or_else(|e| Err(format!("worker join: {e}")));
    match result {
        Ok((released, report)) => {
            k2_core::log_debug!(
                "[tunnel] identity RELEASED for subdomain {:?} (mode={mode:?}, \
                 upstream_reported={}, queued={}, local_only={})",
                released.subdomain,
                released.upstream_reported,
                released.queued,
                released.local_only
            );
            emit_identity_events(&report);
            let mut v = serde_json::to_value(&released).unwrap_or_else(|_| serde_json::json!({}));
            if let Some(obj) = v.as_object_mut() {
                obj.insert(
                    "identityChange".to_string(),
                    serde_json::to_value(&report).unwrap_or(serde_json::Value::Null),
                );
            }
            CliResponse::ok_json(v.to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// [`handle_release`] for a caller off the async runtime (the owner's
/// card for released names, `crate::names_release_card`): the same
/// release and events; the release report (with `identityChange`) as JSON.
pub fn release_blocking(mode: ReleaseMode, daemon_port: u16) -> Result<serde_json::Value, String> {
    let (released, report) = identity::release(mode, daemon_port, &FrpcBinary::Auto)?;
    k2_core::log_debug!(
        "[tunnel] identity RELEASED for subdomain {:?} from the names card (mode={mode:?}, \
         upstream_reported={}, queued={}, local_only={})",
        released.subdomain,
        released.upstream_reported,
        released.queued,
        released.local_only
    );
    emit_identity_events(&report);
    let mut v = serde_json::to_value(&released).map_err(|e| format!("release report: {e}"))?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert(
            "identityChange".to_string(),
            serde_json::to_value(&report).map_err(|e| format!("identity report: {e}"))?,
        );
    }
    Ok(v)
}

/// `mode=forget` → [`ReleaseMode::ForgetLocal`]; anything else releases.
pub fn release_mode(params: &std::collections::HashMap<String, String>) -> ReleaseMode {
    match params.get("mode").map(|s| s.trim().to_ascii_lowercase()) {
        Some(m) if m == "forget" || m == "local" => ReleaseMode::ForgetLocal,
        _ => ReleaseMode::Release,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEON P1-4: the URL `tunnel_identity_changed` carries is in the zone
    /// the box is served in, the same one `tunnel_status_changed` beside it
    /// carries (k2.dev on a K5 box that kept its k2.dev name).
    #[test]
    fn brand_rule_the_identity_event_url_is_in_the_zone_the_box_is_served_in() {
        let held = crate::held_names_tests::HeldBox::paired("moved");
        assert_eq!(identity_public_url("moved"), Some(format!("https://{}", k2_core::hosts::box_host("moved"))), "no list: the build's");
        assert_eq!(identity_public_url(""), None, "no subdomain, no URL");
        let Some(kept) = crate::held_names_tests::other_zone() else {
            return; // a partner: no list in our zones is its
        };
        held.hold("moved", &[kept], 1);
        assert_eq!(identity_public_url("moved").as_deref(), Some(format!("https://moved.{kept}").as_str()));
    }
}
