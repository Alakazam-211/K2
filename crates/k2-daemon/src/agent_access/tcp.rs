//! The TCP dispatcher's arm for the phone-approval routes: the key store
//! (`/cli/approve/keys/*`) and `/cli/agent-access/request-on`. The
//! dispatcher's role gate has already run for a login; this reads the
//! body (capped), works out who is calling from the raw credential (a
//! paired phone's device session vs a desktop login), and hops to a
//! blocking thread.

use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

use serde_json::Value;

use super::keys::{self, Door};
use super::{refuse, REQUEST_ON};
use crate::cli_response::CliResponse;
use crate::routes::http;

/// An enrolment bundle (an attestation is ~6 KB) plus the JSON around it.
pub(crate) const MAX_BODY: usize = 64 * 1024;

pub(crate) const ROUTES: &[&str] = &[REQUEST_ON, keys::CHALLENGE, keys::ADD, keys::LIST, keys::REMOVE];
pub(crate) const POST_ROUTES: &[&str] = &[REQUEST_ON, keys::CHALLENGE, keys::ADD, keys::REMOVE];

pub(crate) fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

/// Route one request (blocking: the store, the attestation check).
pub(crate) fn handle(path: &str, door: &Door, is_post: bool, body: &[u8]) -> CliResponse {
    if !is_route(path) {
        return CliResponse::not_found();
    }
    let post_route = POST_ROUTES.contains(&path);
    if post_route && !is_post {
        return refuse(405, "method_not_allowed", "POST required");
    }
    if !post_route && is_post {
        return refuse(405, "method_not_allowed", "use GET");
    }
    let b: Value = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Object(Default::default())
    } else {
        match serde_json::from_slice(body) {
            Ok(v @ Value::Object(_)) => v,
            _ => return refuse(400, "bad_request", "the body must be one JSON object"),
        }
    };
    match path {
        REQUEST_ON => match door {
            Door::Phone(p) => super::request_on::handle(p, &b),
            _ => refuse(
                403,
                "phone_only",
                "request-on is for a paired phone's sign-in; at the desktop, turn a permission on with POST /cli/agent-access/set",
            ),
        },
        keys::CHALLENGE => keys::challenge(door, &b),
        keys::ADD => keys::add(door, &b, keys::app_attest),
        keys::LIST => keys::list(door),
        _ => keys::remove(door, &b),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve(stream: &mut TcpStream, buf: &mut [u8], is_post: bool, p: &str, query: &str, bearer: Option<&str>, owner_token: &str) {
    let body = if is_post {
        match http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
            Ok(b) => b,
            Err(_) => {
                let r = refuse(413, "bad_request", format!("request bodies here are at most {} KiB", MAX_BODY / 1024));
                http::send_response(stream, r.status, r.content_type, &r.body).await;
                return;
            }
        }
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    let door = Door::from_token(super::presented(query, bearer), owner_token);
    let p = p.to_string();
    let r = tokio::task::spawn_blocking(move || handle(&p, &door, is_post, &body))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    http::send_response(stream, r.status, r.content_type, &r.body).await;
}

/// The dispatcher's arm for the switch routes that take `?project=&enable=`
/// (`presence::is_query_door`): the query and a JSON body merged once (the
/// gate and the handler read the same values), then the loosening gate.
pub(crate) async fn serve_query_door(stream: &mut TcpStream, buf: &mut [u8], p: &str, path: &str, query: &str, bearer: Option<&str>, owner_token: &str) {
    let body = http::read_post_body(&mut *stream, buf).await;
    if !http::token_ok(query, owner_token) {
        let r = CliResponse::forbidden();
        http::send_response(stream, r.status, r.content_type, &r.body).await;
        return;
    }
    let mut params = http::parse_params(path, query);
    http::merge_json_object_params(&mut params, &body);
    let cred = super::presence::credential_from_tcp(p, query, bearer, owner_token);
    let p = p.to_string();
    let r = tokio::task::spawn_blocking(move || super::presence::query_door(&cred, &p, &params))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    http::send_response(stream, r.status, r.content_type, &r.body).await;
}

/// `POST /cli/settings/update` after the dispatcher's method and token
/// checks. LM5: owner-only keys need the Owner; remote-access keys need
/// Owner or Admin (both enforced key-aware in the handler). 0.46.20:
/// raising a server-wide master takes the person present
/// (`presence::settings_masters_door`). MC-9: the audit names the person
/// (`fallback` when the request names none). Off the async runtime:
/// turning a multiplayer core off writes its live docs back to disk before
/// the answer. TP4: the merged settings echo hides credentials from every
/// caller but the owner daemon token.
pub(crate) async fn serve_settings_update(stream: &mut TcpStream, buf: &mut [u8], query: &str, bearer: Option<&str>, owner_token: &str, fallback: &str) {
    let actor = crate::settings_routes::SettingsActor::from_query(query, owner_token);
    let body = http::read_post_body(&mut *stream, buf).await;
    let by = http::actor_label(query, owner_token, bearer).unwrap_or_else(|| fallback.to_string());
    let cred = super::presence::credential_from_tcp("/cli/settings/update", query, bearer, owner_token);
    let updated = tokio::task::spawn_blocking(move || {
        super::presence::settings_masters_door(&cred, &body, |b| crate::settings_routes::handle_settings_update_as(b, actor, &by))
    })
    .await
    .unwrap_or_else(|e| CliResponse::internal_error(e));
    let result = crate::settings_routes::redact_settings_response(updated, http::token_is_owner(query, owner_token));
    http::send_response(stream, result.status, "application/json", &result.body).await;
}
