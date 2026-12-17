//! HTTP route dispatcher for the k2-daemon binary.
//!
//! Pre-0.39.0 this entire function body lived inline in `main.rs`'s
//! `handle_connection`. Extraction is a mechanical move — every match
//! arm, every per-route comment, every method-gating guard is preserved
//! verbatim. HTTP framing helpers (`send_response`, `send_cors_preflight`,
//! `require_post`, `read_post_body`, `token_ok`, `parse_params`) live in
//! the sibling `routes::http` module; the dispatch sub-helpers
//! (`handle_archive_orphans`, `dispatch_unit6_post`) live at the bottom
//! of this file.
//!
//! `/cli/*` POST routes use `super::http::require_post` to enforce
//! method gating per [[feedback_post_only_route_guards]] memory; the
//! starts_with arms (`/cli/git/`, `/cli/workspaces/`,
//! `/cli/focus-groups/`, `/cli/sections/`, `/cli/workspace-layouts/`,
//! `/cli/timer/`, `/cli/presets/`, `/cli/window-state/`,
//! `/cli/projects/`, `/cli/fs/`, `/cli/chat/`, `/cli/themes/`,
//! `/cli/skill-layers/`, `/cli/review-checklist/`, `/cli/inbox/`)
//! inherit the gate from the top-level `method != "GET" && !(is_post &&
//! post_allowed)` 405 short-circuit. See `feedback_post_only_route_guards`
//! for the full rationale.

use std::time::Duration;

use tokio::io::AsyncReadExt;
// #651: `flush()` on the TcpStream before the restart handler triggers
// graceful shutdown — the 200 MUST be on the wire before the process dies.
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

use super::dispatcher_posts::{dispatch_connect_gap_post, handle_archive_orphans, handle_ensure_cli};
use super::http::presented_bearer;
use k2_core::{cli_name, product_name};

/// Where a connection came from (PRD `prd-connect-login-edge-only-v1.md`
/// §2 — ingress provenance). Decided by the LISTENER that accepted the
/// socket, never by anything the client sends:
///
/// - `Loopback` — the main listener, peer is 127.0.0.1/::1 (desktop app,
///   CLI, local agents). Full surface.
/// - `Lan` — the main listener bound to a LAN address, non-loopback peer
///   (`K2_LISTEN=lan`). Same surface as loopback today. Also a loopback
///   peer that relays someone else through proxy headers (LM4,
///   [`Ingress::reclassify_proxied`]).
/// - `Tunnel { tls }` — the tunnel-ingress listener
///   (`tunnel_ingress_listener.rs`): bytes that arrived through the public
///   K2 Connect tunnel (E2E splice or cleartext frpc). The MOST restricted:
///   no HTML account page, and password login only with a K2 edge
///   attestation (G1–G6). Every existing tunnel rule matches
///   `Tunnel { .. }` and treats both origins alike. `tls` ([`TlsOrigin`])
///   says who ended the visitor's TLS:
///   - [`TlsOrigin::Daemon`] — the E2E path: frpc passed ciphertext through
///     the relay and THIS daemon's E2E listener (`tunnel_tls_listener.rs`)
///     terminated TLS for `<sub>.k2.dev`, then spliced the plaintext to the
///     tunnel-ingress listener (`Route::Daemon`).
///   - [`TlsOrigin::Upstream`] — everything else on that listener: cleartext
///     frpc (E2E off), the hosted web client at `<sub>.app.k2.dev` (TLS
///     ended at Cloudflare / our edge, PRD hosted-web-client §2), a local
///     process dialing the port, and a main-listener connection that
///     [`crate::splice_guard::settle_ingress`] re-tags as tunnel.
///
///   The tag is set by the tunnel-ingress listener from daemon-internal
///   provenance only: the E2E splice marks its own upstream socket
///   ([`crate::splice_guard::mark_e2e_daemon`]) before it forwards a byte,
///   and the listener looks the accepted peer up after the first byte
///   arrives. No header (`X-Forwarded-Proto`, `Host`, `Forwarded`, an edge
///   attestation…) or other client input can set or change it; anything
///   not provably E2E is `Upstream` (fail closed). Read it with
///   [`Ingress::tls_ended_here_or_local_hop`] / [`Ingress::tls_origin`].
/// - `App` — an App's gateway link (`apps::gateway`, runtime S14): a walled
///   App calling K2 with its App pass. Narrower still: the link's gate
///   admits only the App-facing route table and only that link's pass
///   before any route runs; everywhere else it is treated like `Tunnel`
///   (never local, never vouched for).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ingress {
    Loopback,
    Lan,
    Tunnel { tls: TlsOrigin },
    App,
}

/// Who terminated the visitor's TLS for an [`Ingress::Tunnel`] request.
/// Set only by the tunnel-ingress listener from daemon-internal splice
/// provenance (see [`Ingress`]); never from a header or client input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsOrigin {
    /// This daemon ended TLS itself (the E2E listener's `Route::Daemon`
    /// splice): the relay only ever carried ciphertext.
    Daemon,
    /// TLS (if any) ended before the bytes reached this daemon: cleartext
    /// frpc, the edge-terminated hosted web client, or anything else that
    /// is not provably the E2E splice.
    Upstream,
}

impl TlsOrigin {
    /// Stable token for logs / audit (`daemon` | `upstream`).
    pub fn as_str(self) -> &'static str {
        match self {
            TlsOrigin::Daemon => "daemon",
            TlsOrigin::Upstream => "upstream",
        }
    }
}

impl Ingress {
    /// A tunnel request whose TLS was ended upstream (or not provably by
    /// this daemon). For constructing values; MATCH with `Tunnel { .. }`.
    pub const TUNNEL_UPSTREAM: Ingress = Ingress::Tunnel { tls: TlsOrigin::Upstream };
    /// A tunnel request that arrived through the E2E splice (this daemon
    /// ended TLS). For constructing values; MATCH with `Tunnel { .. }`.
    pub const TUNNEL_DAEMON_TLS: Ingress = Ingress::Tunnel { tls: TlsOrigin::Daemon };

    /// True for either tunnel origin (what `== Ingress::Tunnel` meant
    /// before the TLS-origin tag).
    pub fn is_tunnel(self) -> bool {
        matches!(self, Ingress::Tunnel { .. })
    }

    /// The tunnel TLS origin; `None` off the tunnel.
    pub fn tls_origin(self) -> Option<TlsOrigin> {
        match self {
            Ingress::Tunnel { tls } => Some(tls),
            Ingress::Loopback | Ingress::Lan | Ingress::App => None,
        }
    }

    /// True when the daemon can PROVE, from its own listeners, that either
    /// it ended the client's TLS itself or the last hop was local:
    ///
    /// - `Loopback` → true (same machine, no network hop).
    /// - `Lan` → true (the main listener on a LAN address: the "local hop").
    ///   **Limit:** a Lan request may come from the owner's own reverse
    ///   proxy (or a loopback relay re-tagged by
    ///   [`Ingress::reclassify_proxied`]) that ended TLS upstream; the daemon
    ///   cannot see that, so this reads true for it. Hence the name: it
    ///   proves the last hop was local/LAN, not that the daemon holds the
    ///   client's TLS session.
    /// - `Tunnel { tls: Daemon }` → true (the E2E splice: this daemon ended TLS).
    /// - `Tunnel { tls: Upstream }` → false (cleartext frpc, the edge-ended
    ///   hosted web client, or not provably E2E).
    /// - `App` → false (an App's gateway link is never vouched for).
    pub fn tls_ended_here_or_local_hop(self) -> bool {
        match self {
            Ingress::Loopback | Ingress::Lan => true,
            Ingress::Tunnel { tls: TlsOrigin::Daemon } => true,
            Ingress::Tunnel { tls: TlsOrigin::Upstream } => false,
            Ingress::App => false,
        }
    }

    /// Classify a main-listener connection from its peer address (I4).
    pub fn from_peer(peer: std::net::SocketAddr) -> Self {
        if peer.ip().is_loopback() {
            Ingress::Loopback
        } else {
            Ingress::Lan
        }
    }

    /// LM4 — a loopback connection that carries a proxy header
    /// (`X-Forwarded-For`, `Forwarded`, `X-Real-IP`, any
    /// `Tailscale-User-*`) is a local reverse proxy relaying someone
    /// else: treat it as `Lan` for the whole request (login caps apply,
    /// it is not "local"). No such header → unchanged. `Lan` / `Tunnel`
    /// are never changed.
    pub fn reclassify_proxied(self, request_head: &str) -> Self {
        if self != Ingress::Loopback {
            return self;
        }
        // Header names only: skip the request line, stop at the blank
        // line (a peeked body is not headers).
        let proxied = request_head
            .lines()
            .skip(1)
            .take_while(|line| !line.trim().is_empty())
            .any(|line| {
            let Some((name, _)) = line.split_once(':') else {
                return false;
            };
            super::forwarded::names_a_proxy_hop(&name.trim().to_ascii_lowercase())
        });
        if proxied {
            Ingress::Lan
        } else {
            self
        }
    }

    /// The audit-log token (L1 `ingress` field for un-attested requests).
    pub fn as_str(self) -> &'static str {
        match self {
            Ingress::Loopback => "loopback",
            Ingress::Lan => "lan",
            Ingress::Tunnel { .. } => "tunnel",
            Ingress::App => "app-link",
        }
    }
}

/// Power-helper S1 — may this request cause the admin dialog on the
/// host? Local = the loopback listener (never LAN, never the Connect
/// tunnel). Admin = the owner token or an Admin/Owner login (an agent
/// passport or a Member login is neither).
fn helper_caller(ingress: Ingress, query: &str, owner_token: &str) -> crate::power::HelperCaller {
    crate::power::HelperCaller {
        local: ingress == Ingress::Loopback,
        admin: super::http::token_is_owner_or_admin(query, owner_token),
    }
}

#[path = "dispatcher_device_pair.rs"]
mod device_pair;
use device_pair::{device_audit, device_caller};

/// `POST /cli/auth/device/pair-code` (see `crate::connect_device_routes`):
/// the caller, the browser refusal, the target rule, a login's password
/// re-check behind the login limiter (F1), the mint throttle (F4), the owner
/// token's own check (`device_pair::owner_pair_check`), the mint, and one audit row (F2).
#[allow(clippy::too_many_arguments)]
async fn device_pair_code(
    limiter: &crate::login_throttle::LoginLimiter,
    owner_token: &str,
    stream: &tokio::net::TcpStream,
    ingress: Ingress,
    query: &str,
    headers_blob: &str,
    cookie_only: bool,
    web: bool,
    body: Vec<u8>,
) -> crate::cli_response::CliResponse {
    use crate::connect_device_routes as dev;
    let relay = relay_client_ip(ingress, stream);
    // Review L1: the relay's address on the tunnel, else the socket peer.
    let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
    let Some(caller) = device_caller(query, owner_token) else {
        return dev::login_required();
    };
    let actor = caller.actor();
    let audit = |target: &str, outcome: &str| device_audit("device-pair-code", target, outcome, ingress, &ip, web, Some(&actor));
    if cookie_only || super::http::request_is_browser_shaped(headers_blob) {
        audit("", "refused_browser");
        return dev::browser_refused();
    }
    let req = match dev::parse_pair_code_body(&body) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let target = match dev::pre_password_checks(&caller, &req) {
        Ok(t) => t,
        Err(r) => {
            audit(req.user.as_deref().unwrap_or(""), "refused");
            return r;
        }
    };
    // prd-voice-chat-only-members-v1 §6.5 (V15): no phone pairing for a
    // Voice & Chat only login, the owner pairing on its behalf included.
    // (The person signs in on a phone with their password instead.)
    if k2_core::connect_users::is_voice_chat_only(&target) {
        audit(&target, "refused_voice_chat");
        return dev::refusal(
            "400 Bad Request",
            "voice_chat_no_phone",
            "a Voice & Chat only login can't be paired with a code; it signs in on the phone with its password",
        );
    }
    if let crate::connect_device_routes::Caller::Login { username, .. } = &caller {
        let trusted = trusted_proxies_from_env();
        let peer = peer_ip(stream);
        let key = login_throttle_key(ingress, None, peer, headers_blob, &trusted, relay);
        let anonymous = login_client_trust(ingress, None, peer, headers_blob, &trusted, relay).under_global_ceiling();
        if let Some((bucket, limit, _)) = key.connect_bucket() {
            if limiter.check_and_record_with_limit(&bucket, limit, limiter.now()) == crate::login_throttle::Verdict::Limited {
                audit(username, "rate_limited");
                return dev::rate_limited();
            }
        }
        if anonymous && limiter.global_ceiling_reached(crate::login_throttle::Door::Connect, limiter.now()) {
            audit(username, "rate_limited");
            return dev::rate_limited();
        }
        let (u, pw) = (username.clone(), req.password.clone().unwrap_or_default());
        let outcome = crate::rt::spawn_blocking(move || k2_core::connect_users::check_and_record(&u, &pw))
            .await
            .unwrap_or(k2_core::connect_users::LoginOutcome::BadCreds);
        if outcome != k2_core::connect_users::LoginOutcome::Ok {
            if anonymous {
                limiter.record_global_failure(crate::login_throttle::Door::Connect, limiter.now());
            }
            let why = if outcome == k2_core::connect_users::LoginOutcome::LockedOut { "locked" } else { "bad_creds" };
            audit(username, why);
            tokio::time::sleep(Duration::from_millis(500)).await;
            return dev::password_invalid();
        }
    }
    // 0.46.20: counted before the owner check, so nothing raises this computer's prompt past it.
    if limiter.check_and_record_with_limit(&format!("pair-code:{target}"), dev::MINT_LIMIT, limiter.now())
        == crate::login_throttle::Verdict::Limited
    {
        audit(&target, "rate_limited");
        return dev::rate_limited();
    }
    if let Err(r) = device_pair::owner_pair_check(&caller, &target, req.confirm_token.clone()).await {
        audit(&target, "refused_confirm");
        return r;
    }
    let host = crate::boot_status::public_host();
    let (t, a, o) = (target.clone(), actor.clone(), super::http::extract_token(query).and_then(k2_core::connect_users::session_other_app));
    let r = crate::rt::spawn_blocking(move || dev::mint_response_for(&t, &a, host.as_deref(), o.as_deref()))
        .await
        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
    let minted = r.status.starts_with("200");
    audit(&target, if minted { "ok" } else { "refused" });
    if minted {
        // 0.46.6: report the code `expired` when its ten minutes end unused.
        dev::schedule_expiry_sweep();
    }
    r
}

/// `POST /cli/auth/device/pair` (Public): the browser-page refusal (F5),
/// the per-client and global limiter buckets (F3, no audit row once
/// limited), the redeem, the audit row with the minting actor (F2), and
/// the paired notice (F1).
///
/// `check`: `POST /cli/auth/device/pair/check` instead: the same refusal,
/// buckets and failure accounting (so it is no cheaper a guessing oracle),
/// but the code is only looked at, never used; a failed check is audited
/// as `device-pair-check`, a successful one is not audited.
async fn device_pair(
    limiter: &crate::login_throttle::LoginLimiter,
    stream: &tokio::net::TcpStream,
    ingress: Ingress,
    headers_blob: &str,
    web: bool,
    body: Vec<u8>,
    check: bool,
) -> crate::cli_response::CliResponse {
    use crate::connect_device_routes as dev;
    let started = std::time::Instant::now();
    if super::http::pair_request_is_browser_shaped(headers_blob) {
        return dev::pair_browser_refused();
    }
    let trusted = trusted_proxies_from_env();
    let peer = peer_ip(stream);
    let relay = relay_client_ip(ingress, stream);
    let key = login_throttle_key(ingress, None, peer, headers_blob, &trusted, relay);
    let anonymous = login_client_trust(ingress, None, peer, headers_blob, &trusted, relay).under_global_ceiling();
    let bucket = match &key {
        ThrottleKey::Client(ip) => Some((format!("pair:{ip}"), dev::PAIR_LIMIT)),
        ThrottleKey::TunnelShared => Some(("pair:tunnel:-".to_string(), crate::login_throttle::TUNNEL_SHARED_LIMIT)),
        ThrottleKey::Uncapped => None,
    };
    if let Some((b, limit)) = bucket {
        if limiter.check_and_record_with_limit(&b, limit, limiter.now()) == crate::login_throttle::Verdict::Limited {
            return dev::rate_limited();
        }
    }
    if anonymous && limiter.global_ceiling_reached(crate::login_throttle::Door::Connect, limiter.now()) {
        return dev::rate_limited();
    }
    let reply = crate::rt::spawn_blocking(move || {
        let host = crate::boot_status::public_host();
        if check {
            dev::handle_pair_check(&body, host.as_deref())
        } else {
            dev::handle_pair(&body, host.as_deref())
        }
    })
        .await
        .unwrap_or_else(|e| dev::PairReply {
            response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
            user: String::new(),
            outcome: "error",
            paired: None,
            redeem_ms: None,
        });
    if reply.response.status.starts_with("401") && anonymous {
        limiter.record_global_failure(crate::login_throttle::Door::Connect, limiter.now());
    }
    let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
    if check {
        if reply.outcome != "ok" {
            device_audit("device-pair-check", &reply.user, reply.outcome, ingress, &ip, web, None);
        }
        return reply.response;
    }
    let minted_by = reply.paired.as_ref().map(|(_, m, _)| m.clone());
    device_audit("device-pair", &reply.user, reply.outcome, ingress, &ip, web, minted_by.as_deref());
    if let Some((name, minted_by, _)) = reply.paired.clone() {
        let user = reply.user.clone();
        let _ = crate::rt::spawn_blocking(move || dev::notify_paired(&user, &name, &minted_by)).await;
    }
    // 0.46.6: one timing line per redeem (outcome + ms; never the code,
    // token or device). total_ms runs to here: throttle, redeem, audit and
    // the paired notice.
    k2_core::log_debug!(
        "{}",
        dev::pair_timing_line(reply.outcome, reply.redeem_ms, started.elapsed().as_secs_f64() * 1000.0)
    );
    reply.response
}

/// `POST /cli/auth/device/password-ticket` (Public, K2 Companion
/// 2026-11-17): the browser-page refusal, the login limiter's per-client
/// and global buckets (as a login's password re-check for a pairing code),
/// the ticket attempt through the login's lockout, one audit row
/// (`device-password-ticket`), and the login's fixed delay on a 401.
async fn device_password_ticket(
    limiter: &crate::login_throttle::LoginLimiter,
    stream: &tokio::net::TcpStream,
    ingress: Ingress,
    headers_blob: &str,
    web: bool,
    body: Vec<u8>,
) -> crate::cli_response::CliResponse {
    use crate::connect_device_routes as dev;
    if super::http::pair_request_is_browser_shaped(headers_blob) {
        return dev::ticket_browser_refused();
    }
    let trusted = trusted_proxies_from_env();
    let peer = peer_ip(stream);
    let relay = relay_client_ip(ingress, stream);
    let key = login_throttle_key(ingress, None, peer, headers_blob, &trusted, relay);
    let anonymous = login_client_trust(ingress, None, peer, headers_blob, &trusted, relay).under_global_ceiling();
    if let Some((bucket, limit, _)) = key.connect_bucket() {
        if limiter.check_and_record_with_limit(&bucket, limit, limiter.now()) == crate::login_throttle::Verdict::Limited {
            return dev::rate_limited();
        }
    }
    if anonymous && limiter.global_ceiling_reached(crate::login_throttle::Door::Connect, limiter.now()) {
        return dev::rate_limited();
    }
    let lock_ip: Option<String> = key.connect_bucket().map(|(_, _, ip)| ip.to_string());
    let reply = crate::rt::spawn_blocking(move || dev::handle_password_ticket(&body, lock_ip.as_deref()))
        .await
        .unwrap_or_else(|e| dev::TicketReply {
            response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
            user: String::new(),
            outcome: "error",
        });
    let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
    device_audit("device-password-ticket", &reply.user, reply.outcome, ingress, &ip, web, None);
    if reply.response.status.starts_with("401") {
        if anonymous {
            limiter.record_global_failure(crate::login_throttle::Door::Connect, limiter.now());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    reply.response
}

/// App phone pairing's redeems and checks per window through one App's
/// link (a BFF redeems for its phones from one socket), V21.
const APP_PAIR_LINK_PER_APP: usize = 60;
/// Through every App's link together per window.
const APP_PAIR_LINK_ALL_APPS: usize = 300;
/// Per client address per window off a link (a check plus a redeem is 2).
const APP_PAIR_PER_CLIENT: usize = 10;

fn app_pair_rate_limited() -> crate::cli_response::CliResponse {
    let mut extra = serde_json::Map::new();
    extra.insert("retryAfterMs".into(), serde_json::json!(crate::login_throttle::WINDOW_SECS * 1000));
    crate::app_pairing::refusal_with("429 Too Many Requests", "rate_limited", "too many pairing tries: wait a few minutes", extra)
}

/// `POST /cli/skin/pair` and `/cli/skin/pair/check` (App phone pairing,
/// Public: the code is the credential). Throttles first (R4, V21): on an
/// App's link its own per-App and link-wide keys; elsewhere a per-client
/// bucket and pairing's own global ceiling for anonymous callers (never
/// the App-login door, so bad codes never lock out App logins). Then the
/// handler (browser shape, the code, the re-checks, the audit row) and a
/// 200 ms delay on a 401.
async fn app_pair_public(
    limiter: &crate::login_throttle::LoginLimiter,
    stream: &tokio::net::TcpStream,
    ingress: Ingress,
    headers_blob: &str,
    body: Vec<u8>,
    check: bool,
) -> crate::cli_response::CliResponse {
    use crate::login_throttle::{Door, Verdict, PAIR_KEY_PREFIX};
    let link = crate::apps::gateway::current().map(|l| l.service_id.clone());
    let now = limiter.now();
    let mut anonymous = false;
    match &link {
        Some(svc) => {
            if limiter.check_and_record_with_limit(&format!("{PAIR_KEY_PREFIX}link:{svc}"), APP_PAIR_LINK_PER_APP, now) == Verdict::Limited
                || limiter.check_and_record_with_limit(&format!("{PAIR_KEY_PREFIX}link:*"), APP_PAIR_LINK_ALL_APPS, now) == Verdict::Limited
            {
                return app_pair_rate_limited();
            }
        }
        None => {
            let trusted = trusted_proxies_from_env();
            let peer = peer_ip(stream);
            let relay = relay_client_ip(ingress, stream);
            if let ThrottleKey::Client(ip) = skin_login_throttle_key(ingress, peer, headers_blob, &trusted, relay) {
                if limiter.check_and_record_with_limit(&format!("{PAIR_KEY_PREFIX}{ip}"), APP_PAIR_PER_CLIENT, now) == Verdict::Limited {
                    return app_pair_rate_limited();
                }
            }
            anonymous = skin_login_client_trust(ingress, peer, headers_blob, &trusted, relay).under_global_ceiling();
            if anonymous && limiter.global_ceiling_reached(Door::AppPair, now) {
                return app_pair_rate_limited();
            }
        }
    }
    let ctx = crate::app_pairing::guest_routes::Ctx {
        link_app: link,
        ip: client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string()),
    };
    let headers = super::http::request_head(headers_blob).to_string();
    let reply = crate::rt::spawn_blocking(move || {
        if check {
            crate::app_pairing::guest_routes::handle_check(&body, &headers, &ctx)
        } else {
            crate::app_pairing::guest_routes::handle_redeem(&body, &headers, &ctx)
        }
    })
    .await
    .unwrap_or_else(|e| crate::app_pairing::guest_routes::Reply {
        response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
        outcome: "error".into(),
    });
    if reply.response.status.starts_with("401") {
        if anonymous {
            limiter.record_global_failure(Door::AppPair, limiter.now());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    reply.response
}

/// 0.45.7 — who drives a `/cli/tunnel/*` request, for the tunnel audit
/// line and the stop reason: the actor kind (`owner-token`,
/// `user:<name>` for a Connect login such as an ops or remote user,
/// `agent:<handle>` for a session passport, `app:`/`app-token:`) plus the
/// ingress (`loopback` = on the box, `lan`, `tunnel` = a remote client
/// through K2 Connect). Never a token.
fn tunnel_route_caller(query: &str, owner_token: &str, ingress: Ingress) -> String {
    let who = super::http::actor_label(query, owner_token, None)
        .unwrap_or_else(|| "unauthenticated".to_string());
    format!("{who} via {}", ingress.as_str())
}

/// 0.45.7 — the audit line for a mutating `/cli/tunnel/*` request
/// (`None` for reads and every other path). `path` is the bare path (the
/// query, which may carry `?token=`, is never part of it).
fn tunnel_route_audit_line(method: &str, path: &str, caller: &str) -> Option<String> {
    if !path.starts_with("/cli/tunnel/") || !super::http::method_may_mutate(method) {
        return None;
    }
    Some(format!("[tunnel/route] {method} {path} caller={caller}"))
}

/// Outcome of [`handle_one_request`] — tells the outer keep-alive loop
/// whether to wait for the next request on this socket or tear it down.
///
/// **`KeepAlive`** — a regular HTTP response was sent and the client
/// didn't request close. Loop and serve the next request on the same
/// socket.
///
/// **`Done`** — close the socket. Reasons:
/// - WS upgrade handed off; the WS handler owned read/write semantics
///   for the lifetime of the upgraded connection.
/// - Client sent `Connection: close` in the request headers.
/// - Auth failure, malformed request, or any other early-exit path
///   (closing is the safe default — if a client is sending broken
///   requests we don't want to amplify the problem by keeping the
///   connection alive).
/// - Idle-timeout while waiting for the next request.
enum DispatchOutcome {
    /// HTTP request handled; outer loop should poll for the next one.
    KeepAlive,
    /// Close the socket — WS handoff, client close request, error, or
    /// idle timeout.
    Done,
}

/// How long to wait for the next request on an idle keep-alive socket
/// before closing it. 60 s is comfortably longer than the renderer's
/// slowest poll cycle (~30 s) so idle connections recycle without
/// hoarding fds, but short enough that abandoned sockets don't sit
/// indefinitely.
pub(crate) const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Cap on requests served per TCP connection. A pathological client
/// loop can't infinitely hold a single socket open. 10 000 is plenty
/// for any sane session; at 2 s/poll that's ~5.5 hours of nonstop
/// polling on one socket before recycle.
const KEEP_ALIVE_MAX_REQUESTS: u32 = 10_000;

/// Cap on the request HEAD (request line + headers) the dispatcher will
/// buffer/parse. 16KB gives legacy query-string clients 4× the old 4KB
/// peek window; anything larger gets an explicit `414` instead of the
/// pre-0.39.45 silent query truncation (GH #35/#37). Long values belong
/// in POST bodies, which `read_post_body` streams without this cap.
const REQUEST_HEAD_MAX: usize = 16 * 1024;

pub use super::sign_in_root::{app_web_root_location, tunnel_root_location_for};
use super::sign_in_root::{account_served_in_edge_mode, tunnel_root_redirect_location};

// ── Login throttle keys (LM1/LM2, prd-lan-mode-toggle-tls-docs-v1) ──────
//
// What each listener can truly know about the client:
//
// - `Loopback` — the peer is this machine. A local reverse proxy (Caddy,
//   a BYO BFF, `tailscale serve`) is the only party that can name the real
//   client, and it does so by APPENDING to `X-Forwarded-For`. Only the
//   RIGHT-MOST hop is the proxy's own observation; everything to its left
//   (and any `CF-Connecting-IP`, which generic proxies pass through
//   untouched) may be client-written.
// - `Lan` — the socket peer IS the client (or a LAN proxy). Forwarded
//   headers are client-writable, so they are honoured only when the peer
//   is listed in `K2_LOGIN_TRUSTED_PROXIES`.
// - `Tunnel` — every request arrives from the local TLS splice / frpc on
//   127.0.0.1, and the relay is TLS passthrough, so nothing in the request
//   identifies the client and nobody upstream strips headers. The ONLY
//   trustworthy client address is the one inside a verified K2 edge
//   attestation (`X-K2-Edge-Sig`, signed `ip=` field). Forwarded headers on
//   this listener are always ignored.

/// Env var: comma/space-separated IPs of LAN reverse proxies whose
/// right-most `X-Forwarded-For` hop may key the login throttle.
const TRUSTED_PROXIES_ENV: &str = "K2_LOGIN_TRUSTED_PROXIES";

/// Which per-IP bucket (if any) a login attempt counts against.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ThrottleKey {
    /// A client address the listener can vouch for (5 / 300 s).
    Client(String),
    /// Unattested tunnel Connect login (`connectLoginIngress=any`): one
    /// shared bucket with the higher LM2 limit.
    TunnelShared,
    /// No per-IP cap (the sign-in lockout, `k2_core::signin_guard`, still applies).
    Uncapped,
}

impl ThrottleKey {
    /// `(table key, limit, audit ip)` for the Connect door.
    fn connect_bucket(&self) -> Option<(String, usize, String)> {
        match self {
            ThrottleKey::Client(ip) => {
                Some((ip.clone(), crate::login_throttle::LIMIT, ip.clone()))
            }
            ThrottleKey::TunnelShared => Some((
                crate::login_throttle::TUNNEL_SHARED_KEY.to_string(),
                crate::login_throttle::TUNNEL_SHARED_LIMIT,
                "-".to_string(),
            )),
            ThrottleKey::Uncapped => None,
        }
    }

    /// Table key for the skin door (only client keys are capped there).
    fn skin_bucket(&self) -> Option<String> {
        match self {
            ThrottleKey::Client(ip) => Some(crate::login_throttle::skin_ip_key(ip)),
            ThrottleKey::TunnelShared | ThrottleKey::Uncapped => None,
        }
    }
}

// One reader for forwarded headers (0.46.20): `super::forwarded`.
use super::forwarded::{parse_hop_ip, rightmost_forwarded_ip};

/// `K2_LOGIN_TRUSTED_PROXIES`, parsed. Exact IP addresses only: a range
/// (`10.0.0.0/24`) or a name is skipped (fails closed), and the log says
/// so once per value ([`parse_trusted_proxies`]).
fn trusted_proxies_from_env() -> Vec<std::net::IpAddr> {
    let raw = std::env::var(TRUSTED_PROXIES_ENV).unwrap_or_default();
    let (ips, skipped) = parse_trusted_proxies(&raw);
    if !skipped.is_empty() {
        static WARNED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let mut last = WARNED.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_deref() != Some(raw.as_str()) {
            k2_core::log_debug!(
                "[login] WARN {TRUSTED_PROXIES_ENV}: skipped {} (exact IP addresses only, not ranges or names; a skipped proxy is not trusted)",
                skipped.join(", ")
            );
            *last = Some(raw.clone());
        }
    }
    ips
}

/// `K2_LOGIN_TRUSTED_PROXIES`'s value (comma- or space-separated): the IP
/// addresses it lists, and every entry that isn't one.
fn parse_trusted_proxies(raw: &str) -> (Vec<std::net::IpAddr>, Vec<String>) {
    let mut ips = Vec::new();
    let mut skipped = Vec::new();
    for entry in raw.split(|c: char| c == ',' || c.is_whitespace()).filter(|e| !e.is_empty()) {
        match parse_hop_ip(entry) {
            Some(ip) => ips.push(ip),
            None => skipped.push(entry.to_string()),
        }
    }
    (ips, skipped)
}

fn peer_ip(stream: &tokio::net::TcpStream) -> Option<std::net::IpAddr> {
    stream.peer_addr().ok().map(|a| a.ip().to_canonical())
}

/// 0.46.3 — the client address the K2 Connect relay saw, for a request on
/// the tunnel-ingress listener: the E2E listener read it from frpc's PROXY
/// v2 header and recorded it against its loopback hop to this listener
/// (`crate::client_ip`). Only this process writes that table, so no
/// header or byte a client sends can name an address here. `None` on any
/// other ingress, a cleartext frpc hop, or an old relay.
fn relay_client_ip(ingress: Ingress, stream: &tokio::net::TcpStream) -> Option<std::net::IpAddr> {
    if !ingress.is_tunnel() {
        return None;
    }
    stream.peer_addr().ok().and_then(crate::client_ip::hop_client_ip)
}

/// The best client address for logs and per-client limits: the relay's
/// observation on the tunnel, else the socket peer.
fn client_ip_for(ingress: Ingress, stream: &tokio::net::TcpStream) -> Option<std::net::IpAddr> {
    relay_client_ip(ingress, stream).or_else(|| peer_ip(stream))
}

/// The client a trusted proxy reported, if the peer is one we trust to
/// report it: a loopback peer on the `Loopback` listener, or a LAN peer
/// listed in `trusted`. A forwarded hop that is itself loopback means the
/// proxy does not know the client either (e.g. a proxy behind the tunnel
/// splice) — treated as no forwarded client at all.
fn proxied_client(
    ingress: Ingress,
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
) -> Option<std::net::IpAddr> {
    // `super::forwarded::Facts::voucher`: a loopback peer on `Loopback`, a
    // loopback (LM4 local proxy) or listed peer on `Lan`; never the tunnel
    // without a verified edge signature, never an App link.
    super::forwarded::Facts::new(ingress, peer, trusted).client_ip(headers_blob)
}

/// T2/LM1/LM2 — Connect `/cli/auth/login` bucket.
///
/// - `Loopback` → uncapped (T3: desktop app, CLI, local agents).
/// - `Tunnel` → the edge-attested client IP, else the address the relay
///   saw (`relay`, 0.46.3); with neither (an attestation without a usable
///   IP, an unattested `any`-mode login through an old relay) → the shared
///   tunnel bucket (never the splice peer `127.0.0.1`, never a forwarded
///   header).
/// - `Lan` → the socket peer, or a trusted LAN proxy's right-most hop.
fn login_throttle_key(
    ingress: Ingress,
    attested_ip: Option<&str>,
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
    relay: Option<std::net::IpAddr>,
) -> ThrottleKey {
    match ingress {
        Ingress::Loopback => ThrottleKey::Uncapped,
        Ingress::Tunnel { .. } => match super::forwarded::Facts::new(ingress, peer, trusted)
            .edge_ip(attested_ip)
            .client_ip(headers_blob)
            .or(relay)
        {
            Some(ip) => ThrottleKey::Client(ip.to_string()),
            None => ThrottleKey::TunnelShared,
        },
        // The link's gate never admits a login route; shared if it did.
        Ingress::App => ThrottleKey::TunnelShared,
        Ingress::Lan => match proxied_client(ingress, peer, headers_blob, trusted).or(peer) {
            Some(ip) => ThrottleKey::Client(ip.to_string()),
            None => ThrottleKey::Client("-".to_string()),
        },
    }
}

/// LM1 — skin `/cli/skin/login` bucket.
///
/// - `Loopback` → a local proxy's right-most `X-Forwarded-For` hop; with
///   none, uncapped (typical skin gateway helper / frpc: do not lock every
///   guest on 127.0.0.1, do not pretend we capped them).
/// - `Lan` → the socket peer, or a trusted LAN proxy's right-most hop.
/// - `Tunnel` → the address the relay saw (`relay`, 0.46.3); without one
///   uncapped: the edge does not attest skin logins, and any forwarded
///   header here is client-written. A shared bucket would let anyone 429
///   every app guest; the per-username lockout still applies.
fn skin_login_throttle_key(
    ingress: Ingress,
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
    relay: Option<std::net::IpAddr>,
) -> ThrottleKey {
    match ingress {
        // No edge signs an app login: `Facts` names no client here.
        Ingress::Tunnel { .. } => match super::forwarded::Facts::new(ingress, peer, trusted).client_ip(headers_blob).or(relay) {
            Some(ip) => ThrottleKey::Client(ip.to_string()),
            None => ThrottleKey::Uncapped,
        },
        // A login through an App's link has its own buckets (per App, per
        // (App, username) failures, link-wide): `apps::gateway::link_login`.
        Ingress::App => ThrottleKey::Uncapped,
        Ingress::Loopback => match proxied_client(ingress, peer, headers_blob, trusted) {
            Some(ip) => ThrottleKey::Client(ip.to_string()),
            None => ThrottleKey::Uncapped,
        },
        Ingress::Lan => match proxied_client(ingress, peer, headers_blob, trusted).or(peer) {
            Some(ip) => ThrottleKey::Client(ip.to_string()),
            None => ThrottleKey::Client("-".to_string()),
        },
    }
}

/// LM4 — how far the daemon can vouch for the client behind a login.
/// Only [`ClientTrust::Anonymous`] logins count toward, and are refused
/// by, the global failed-login ceiling: those are the paths where one
/// attacker can rotate per-IP buckets. Everything else keeps its per-IP
/// bucket and the per-username lockout, and is never refused by the
/// ceiling — so a spray from anywhere cannot lock the owner out of an
/// edge-attested Connect login or the desktop app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientTrust {
    /// This machine (plain loopback: desktop app, CLI, local agents).
    Local,
    /// A client address the daemon can vouch for: the edge-signed `ip=`
    /// of an attested tunnel login, a LAN socket peer, or the right-most
    /// hop of a proxy listed in `K2_LOGIN_TRUSTED_PROXIES`.
    Vouched,
    /// No trustworthy client address: an unattested tunnel login (or an
    /// attestation with no usable IP), any app login over the tunnel, a
    /// local reverse proxy that is not a configured trusted proxy, or a
    /// LAN connection with no peer address.
    Anonymous,
}

impl ClientTrust {
    /// True when this login counts toward (and is refused by) the global
    /// failed-login ceiling.
    fn under_global_ceiling(self) -> bool {
        self == ClientTrust::Anonymous
    }
}

/// `Lan` trust (both doors): the socket peer is vouched for unless it is
/// a loopback address — that is a local reverse proxy relaying someone
/// else (reclassified by [`Ingress::reclassify_proxied`]), and its hop is
/// only vouched for when the operator listed it as a trusted proxy and it
/// actually named a non-loopback client.
fn lan_client_trust(
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
) -> ClientTrust {
    match peer {
        None => ClientTrust::Anonymous,
        Some(p) if !p.is_loopback() => ClientTrust::Vouched,
        Some(p) => {
            let named_client = rightmost_forwarded_ip(headers_blob).is_some_and(|ip| !ip.is_loopback());
            if trusted.contains(&p) && named_client {
                ClientTrust::Vouched
            } else {
                ClientTrust::Anonymous
            }
        }
    }
}

/// LM4 — [`ClientTrust`] for a Connect `/cli/auth/login`.
fn login_client_trust(
    ingress: Ingress,
    attested_ip: Option<&str>,
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
    relay: Option<std::net::IpAddr>,
) -> ClientTrust {
    match ingress {
        Ingress::Loopback => ClientTrust::Local,
        Ingress::Tunnel { .. } => match super::forwarded::Facts::new(ingress, peer, trusted)
            .edge_ip(attested_ip)
            .client_ip(headers_blob)
            .or(relay)
        {
            Some(_) => ClientTrust::Vouched,
            None => ClientTrust::Anonymous,
        },
        Ingress::App => ClientTrust::Anonymous,
        Ingress::Lan => lan_client_trust(peer, headers_blob, trusted),
    }
}

/// LM4 — [`ClientTrust`] for an app `/cli/skin/login`. The edge does not
/// attest app logins: a tunnel app login is vouched for only by the
/// address the relay saw (0.46.3), else anonymous.
fn skin_login_client_trust(
    ingress: Ingress,
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
    relay: Option<std::net::IpAddr>,
) -> ClientTrust {
    match ingress {
        Ingress::Loopback => ClientTrust::Local,
        Ingress::Tunnel { .. } if relay.is_some() => ClientTrust::Vouched,
        Ingress::Tunnel { .. } | Ingress::App => ClientTrust::Anonymous,
        Ingress::Lan => lan_client_trust(peer, headers_blob, trusted),
    }
}

/// LM4 — does this app login count toward (and is it refused by) the
/// box-wide ceiling of anonymous app logins (`Door::Skin`)? Only an
/// anonymous login that did NOT come through an App's link: a link login
/// counts on its App's own failure ceiling (`apps::gateway::link_login`,
/// 0.46.6), so made-up names on one App's public page can't close sign-in
/// on every App and on the box. An `Ingress::App` connection with no link
/// bound stays anonymous.
fn skin_login_under_box_ceiling(trust: ClientTrust, on_link: bool) -> bool {
    !on_link && trust.under_global_ceiling()
}

/// app-user-profile P0 (vs-live U5 d, U21): may this public reset POST go
/// on to the token lookup (and, for a live token, argon2)? Its own door in
/// the limiter: a client address the daemon can vouch for gets
/// [`crate::login_throttle::RESET_LIMIT`] per window, an App's link one
/// bucket per App, and anonymous callers share the reset door's own
/// failure ceiling. `Some(anonymous)` = go on; `None` = 429.
///
/// 0.46.12: on an App's link, the visitor the App's server names
/// (`X-K2-Client-IP`, as on a link login) gets its own
/// [`crate::login_throttle::RESET_LIMIT`] first; a visitor over it is
/// refused without spending the App's bucket, so one visitor's junk resets
/// can't use up every guest's. No visitor named (or a loopback one): only
/// the App's bucket, never one shared visitor key.
fn reset_door_admit(
    limiter: &crate::login_throttle::LoginLimiter,
    ingress: Ingress,
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
    relay: Option<std::net::IpAddr>,
    link_app: Option<&str>,
) -> Option<bool> {
    door_admit(crate::login_throttle::Door::Reset, limiter, ingress, peer, headers_blob, trusted, relay, link_app)
}

/// [`reset_door_admit`] on `door`: App password resets ([`Door::Reset`])
/// and server logins' reset links ([`Door::LoginLink`], 0.46.20) each have
/// their own per-client table and anonymous ceiling.
///
/// [`Door::Reset`]: crate::login_throttle::Door::Reset
/// [`Door::LoginLink`]: crate::login_throttle::Door::LoginLink
#[allow(clippy::too_many_arguments)]
fn door_admit(
    door: crate::login_throttle::Door,
    limiter: &crate::login_throttle::LoginLimiter,
    ingress: Ingress,
    peer: Option<std::net::IpAddr>,
    headers_blob: &str,
    trusted: &[std::net::IpAddr],
    relay: Option<std::net::IpAddr>,
    link_app: Option<&str>,
) -> Option<bool> {
    let now = limiter.now();
    if let (Ingress::App, Some(app)) = (ingress, link_app) {
        if let Some(visitor) = crate::apps::gateway::link_visitor(headers_blob) {
            let key = crate::login_throttle::reset_link_visitor_key(app, visitor);
            if limiter.check_and_record_with_limit(&key, crate::login_throttle::RESET_LIMIT, now) == crate::login_throttle::Verdict::Limited {
                return None;
            }
        }
    }
    let bucket = match (ingress, link_app) {
        (Ingress::App, Some(app)) => Some((crate::login_throttle::reset_link_key(app), crate::login_throttle::RESET_LINK_LIMIT)),
        (Ingress::App, None) => None,
        _ => match skin_login_throttle_key(ingress, peer, headers_blob, trusted, relay) {
            ThrottleKey::Client(ip) => Some((crate::login_throttle::door_ip_key(door, &ip), crate::login_throttle::RESET_LIMIT)),
            ThrottleKey::TunnelShared | ThrottleKey::Uncapped => None,
        },
    };
    if let Some((key, limit)) = bucket {
        if limiter.check_and_record_with_limit(&key, limit, now) == crate::login_throttle::Verdict::Limited {
            return None;
        }
    }
    let anonymous = skin_login_client_trust(ingress, peer, headers_blob, trusted, relay).under_global_ceiling();
    if anonymous && limiter.global_ceiling_reached(door, now) {
        return None;
    }
    Some(anonymous)
}

/// Send `r`, adding `Retry-After` when it is a 429 or a 423 (locked) whose
/// body carries `error.retryAfterSecs` (or a top-level `retryAfterSecs`).
async fn send_with_retry_after(stream: &mut tokio::net::TcpStream, r: &crate::cli_response::CliResponse) {
    if r.status.starts_with("429") || r.status.starts_with("423") {
        let secs = serde_json::from_str::<serde_json::Value>(&r.body).ok().and_then(|v| {
            v.pointer("/error/retryAfterSecs").and_then(serde_json::Value::as_i64).or_else(|| v.get("retryAfterSecs").and_then(serde_json::Value::as_i64))
        });
        if let Some(secs) = secs {
            super::http::send_response_with_headers(stream, r.status, r.content_type, &r.body, &format!("Retry-After: {secs}\r\n")).await;
            return;
        }
    }
    super::http::send_response(stream, r.status, r.content_type, &r.body).await;
}

#[cfg(test)]
#[path = "dispatcher_reset_door_tests.rs"]
mod reset_door_tests;

#[cfg(test)]
#[path = "dispatcher_login_throttle_key_tests.rs"]
mod login_throttle_key_tests;

/// Serve one TCP connection, looping over requests on the same socket
/// (HTTP/1.1 keep-alive).
///
/// **0.39.7 (Issue #2):** pre-0.39.7 this function served exactly ONE request per connection
/// because [`super::http::send_response`] hard-coded `Connection: close`. Combined with the
/// renderer's ~12 `setInterval` HTTP polls, every fetch was a fresh TCP socket; WKWebView's soft
/// `RLIMIT_NOFILE = 256` filled with `CLOSE_WAIT` sockets over ~50 min and the UI locked up.
///
/// Now: the dispatcher loops over [`handle_one_request`] (each one timed by
/// [`crate::slow_request`]) until `Connection: close`, an idle timeout
/// ([`KEEP_ALIVE_IDLE_TIMEOUT`]), a WS handoff or a fatal error.
///
/// `/events` (and the other WS endpoints) are handled the same way as
/// before — on the FIRST request only. After a WS handoff the loop
/// exits because the WS handler now owns read/write semantics on the
/// stream; there is no concept of "another request" on an upgraded
/// connection. The mid-keep-alive WS upgrade case is forbidden by
/// HTTP/1.1 anyway.
pub async fn dispatch(mut stream: TcpStream, state: crate::DaemonState, ingress: Ingress) {
    // 0.46.3: a main-listener connection may be the daemon's own tunnel
    // splice (a nested label whose target is this port). Wait for the
    // first request bytes — the splicer records the socket before it
    // forwards any — then look the peer up; a splice is `Tunnel` for the
    // whole connection, whatever loopback alias it dialed.
    let ingress = match ingress {
        Ingress::Loopback | Ingress::Lan => {
            let mut first = [0u8; 1];
            match tokio::time::timeout(KEEP_ALIVE_IDLE_TIMEOUT, stream.peek(&mut first)).await {
                Ok(Ok(n)) if n > 0 => {}
                _ => return,
            }
            // A compute tenant's job (another K2 server's, walled as its
            // own user on this machine) is never this machine: refused
            // before any trust is decided (review A M2 interim; Linux).
            // It fails closed: on Linux a peer whose socket can't be found
            // live is refused too (review A follow-up).
            let refused = match (stream.local_addr(), stream.peer_addr()) {
                (Ok(local), Ok(peer)) => crate::compute_tenant_guard::refuse_peer(local, peer).map(|why| format!("{why} ({peer})")),
                _ if cfg!(target_os = "linux") => Some("peer address unknown".to_string()),
                _ => None,
            };
            if let Some(why) = refused {
                k2_core::log_debug!("[daemon/compute-guard] refused a main-listener client: {why}");
                use tokio::io::AsyncWriteExt;
                let _ = stream.write_all(&crate::compute_tenant_guard::refusal_response()).await;
                let _ = stream.shutdown().await;
                return;
            }
            crate::splice_guard::settle_ingress(ingress, stream.peer_addr().ok())
        }
        other => other,
    };
    // A′: each request's pass fence lives in this connection's scope; the
    // unread-request probe ([`super::answer_probe`]) lives in it too.
    // 0.47.1: and the request's session token, for an ended session's
    // refusal details ([`crate::session_end_stamp`]).
    super::pass_gate::scope(crate::fs_scope::scope(crate::slow_request::scope(crate::response_wire::scope(crate::agent_walls_owner_token::conn_scope(super::answer_probe::scope(crate::session_end_stamp::scope(async move {
        let mut requests_served: u32 = 0;
        loop {
            // Idle keep-alive wait: not request time (slow_request).
            if !crate::slow_request::request_arrived(&stream, KEEP_ALIVE_IDLE_TIMEOUT).await {
                return;
            }
            super::pass_gate::set_fenced(false);
            crate::fs_scope::reset();
            crate::response_wire::reset();
            crate::session_end_stamp::reset();
            super::answer_probe::start(&[]);
            let mut answered_head = Vec::new();
            // The request's future is boxed before the session writer's scope
            // takes it: handle_one_request's state is very large, and each
            // layer that takes it by value (the scope, its task-local, and
            // for an App's link the gateway's audit and link scopes) would
            // otherwise copy it on the worker's stack. Boxed, only a pointer
            // moves; the scope and every check in it are unchanged.
            let outcome = match crate::apps::compat::door::link_door(&mut stream, ingress).await { Some(keep) => if keep { DispatchOutcome::KeepAlive } else { DispatchOutcome::Done }, // compat doors, App link only
                None => crate::watch_tcp_in_place!(k2_core::terminal::write_floor::scope(Box::pin(handle_one_request(&mut stream, &state, ingress, &mut answered_head)))) };
            match outcome {
                DispatchOutcome::KeepAlive => {
                    // An arm that answered without consuming its request
                    // would get it answered again here, and the client's
                    // next request on this socket would read that answer.
                    // Close instead: the client has its answer. (Seen right
                    // before the answer went out, so the same request sent
                    // again after it is never taken for the old one.)
                    if super::answer_probe::answered_unread() {
                        let line = String::from_utf8_lossy(&answered_head);
                        let line = line.lines().next().unwrap_or("").split('?').next().unwrap_or("");
                        k2_core::log_debug!(
                            "[daemon/keep-alive] {line} was answered without reading its request; closing the connection"
                        );
                        super::answer_probe::close_unread_request(&mut stream, answered_head.len()).await;
                        return;
                    }
                    requests_served = requests_served.saturating_add(1);
                    if requests_served >= KEEP_ALIVE_MAX_REQUESTS {
                        #[cfg(windows)]
                        linger_close(&mut stream).await;
                        return;
                    }
                }
                DispatchOutcome::Done => {
                    #[cfg(windows)]
                    linger_close(&mut stream).await;
                    return;
                }
            }
        }
    })))))))
    .await
}

/// Windows: how long, and how much, [`linger_close`] drains.
#[cfg(windows)]
const LINGER_CAP_TIME: Duration = Duration::from_millis(200);
#[cfg(windows)]
const LINGER_CAP_BYTES: usize = 64 * 1024;

/// Windows: a socket closed while request bytes are still unread is reset
/// (RST), and the client can lose the response already sent to it (a 414
/// for an oversized head arrived as an empty reply). Close gracefully
/// instead: end our side (FIN), read and drop what the client still sends,
/// up to [`LINGER_CAP_BYTES`] or [`LINGER_CAP_TIME`], then close. macOS and
/// Linux close as before.
#[cfg(windows)]
async fn linger_close(stream: &mut TcpStream) {
    let _ = stream.shutdown().await;
    let deadline = tokio::time::Instant::now() + LINGER_CAP_TIME;
    let mut buf = [0u8; 8 * 1024];
    let mut drained = 0usize;
    while drained < LINGER_CAP_BYTES {
        match tokio::time::timeout_at(deadline, stream.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => drained += n,
            // EOF (the client closed), an error, or the time cap.
            _ => break,
        }
    }
}

/// Serve exactly one HTTP request on `stream`, returning whether the
/// outer keep-alive loop should poll for another request.
///
/// `/events` is the one exception: on a valid token we hand off to
/// [`crate::events::serve_events_connection`] which performs the
/// WebSocket upgrade via `tokio_tungstenite::accept_async` — that
/// function consumes the handshake bytes itself, so we DO NOT read
/// the request body here for that route. The WS handler now takes
/// `&mut TcpStream` so we keep ownership of the socket; on return
/// we exit with [`DispatchOutcome::Done`] because the upgraded
/// connection has no concept of a "next request."
/// thread-read-v1: the PERSON login behind a credential — `"owner"` for
/// the owner token, the username of a live Connect session — or `None`
/// for anything else (agent passports, app passes, API keys, no token).
fn read_person_login(query: &str, bearer: Option<&str>, owner_token: &str) -> Option<String> {
    let tok = super::http::extract_token(query)
        .filter(|t| !t.is_empty())
        .or_else(|| bearer.filter(|t| !t.is_empty()))?;
    if super::http::ct_eq_token(tok, owner_token) {
        return Some("owner".to_string());
    }
    k2_core::connect_users::validate_session(tok)
}

async fn handle_one_request(
    stream: &mut TcpStream,
    state: &crate::DaemonState,
    ingress: Ingress,
    // The request's head (request line + headers, through the blank line),
    // for the keep-alive loop's unread-request check. Empty when the head
    // never ended.
    answered_head: &mut Vec<u8>,
) -> DispatchOutcome {
    // Peek just the request line + headers so we can route on path
    // without consuming the body. Enough for WS handshakes (which
    // tokio-tungstenite will re-read) and the small GET bodies (which
    // have no body).
    //
    // 0.39.7: wrap the peek in an idle-timeout so a client that
    // opened a connection and went silent doesn't hold an fd forever.
    // The timeout only covers the wait-for-next-request window; once
    // bytes arrive the request is fully served without further time
    // pressure (LLM inference et al. can legitimately take tens of
    // seconds).
    let mut buf = [0u8; REQUEST_HEAD_MAX];
    let mut n = match tokio::time::timeout(
        KEEP_ALIVE_IDLE_TIMEOUT,
        stream.peek(&mut buf),
    )
    .await
    {
        Ok(Ok(n)) if n > 0 => n,
        // Idle timeout, EOF (peer closed), or read error → close.
        _ => return DispatchOutcome::Done,
    };

    // 0.39.45 (#35/#37): the request HEAD (request line + headers) may
    // not arrive in one TCP segment — and pre-0.39.45 a single peek was
    // all we looked at, so a long URL-encoded query string was parsed
    // from whatever fit in the first 4KB peek and the tail was SILENTLY
    // dropped (the ~2.7KB inbox-body truncation). Keep peeking until the
    // `\r\n\r\n` header terminator is visible, the buffer fills, or the
    // peer stalls past a short deadline. Peeks never consume, so WS
    // handshake handoff and `read_post_body` re-reads are unaffected.
    {
        let head_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") && n < buf.len() {
            if tokio::time::Instant::now() >= head_deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
            n = match stream.peek(&mut buf).await {
                Ok(m) if m > 0 => m,
                _ => return DispatchOutcome::Done,
            };
        }
    }

    // Buffer full and still no header terminator → the request head
    // exceeds what we'll parse. Refuse LOUDLY (414) instead of silently
    // truncating the query string mid-parameter (GH #35/#37 was exactly
    // that failure mode: `success: true` while the durable record lost
    // its tail). Long values belong in a POST body, which has no cap.
    if n == buf.len() && !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(
            &mut *stream,
            "414 URI Too Long",
            "application/json",
            r#"{"error":"request line + headers exceed 16KB; send long values (text/body) in a POST form body instead of the query string"}"#,
        )
        .await;
        return DispatchOutcome::Done;
    }
    if let Some(end) = buf[..n].windows(4).position(|w| w == b"\r\n\r\n") {
        answered_head.extend_from_slice(&buf[..end + 4]);
        super::answer_probe::start(answered_head);
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    // LM4: a local reverse proxy is not "local".
    let ingress = ingress.reclassify_proxied(&req);

    // 0.39.7: parse the request's `Connection:` header. If the client
    // requested close, we still serve THIS request normally, but
    // we return `DispatchOutcome::Done` at the end instead of
    // keep-alive. HTTP/1.0 clients send `close` explicitly; HTTP/1.1
    // clients can send it to opt out of the default keep-alive.
    let client_wants_close = super::http::request_wants_close(&req);

    // COMPAT-58: parse `Authorization: Bearer <sid>.<secret>` while the
    // header blob is still in scope (it's dropped at the bottom of the
    // routing prologue). Consumed ONLY by the dormant scoped arm of
    // `/hook/complete`; the `?token=` fallback keeps every legacy caller
    // unchanged. Cheap, side-effect-free parse → no behavior change.
    let bearer_token = super::http::extract_bearer(&req).map(str::to_string);

    // Hosted web cookie auth (PRD §2.3): Secure flag decision + web-client
    // header detection must run while the request head is still borrowed.
    // 0.46.20: one reader for forwarded headers (`super::forwarded`): a
    // forwarded host or client address counts only from a proxy this daemon
    // trusts (on the tunnel, a verified edge signature), and so does an
    // https claim (0.47.0); without one, the stricter answer (forwarded.rs).
    let trusted_proxies = trusted_proxies_from_env();
    let forwarded = super::forwarded::Facts::new(ingress, peer_ip(stream), &trusted_proxies);
    let request_secure = forwarded.secure(&req);
    let web_client_header = super::http::has_web_client_header(&req);
    // prd-e2e-push-v1 §7.1: a push key must not arrive through the Worker.
    let push_via_web = super::http::push_key_via_web_path(&req);

    let first_line = req.lines().next().unwrap_or("");
    let parts: Vec<&str> = first_line.split_whitespace().collect();
    let (method, path_and_query) = match parts.as_slice() {
        [m, p, ..] => (*m, *p),
        _ => {
            // Consume what we peeked so the error gets delivered.
            let _ = stream.read(&mut buf).await;
            super::http::send_response(&mut *stream, "400 Bad Request", "text/plain", "bad request\n").await;
            return DispatchOutcome::Done;
        }
    };
    crate::slow_request::note_tcp(method, path_and_query, &req); // a slow /cli/* request's line
    // gzip for JSON leaving this machine; the projects list's ETag / 304.
    crate::response_wire::note(crate::response_wire::Request::from_head(
        matches!(ingress, Ingress::Lan | Ingress::Tunnel { .. }),
        method,
        path_and_query,
        &req,
    ).server_version(ingress == Ingress::Loopback)); // X-K5-Server-Version on a /cli/* answer

    // H5 (E2E splice hardening): reject `Transfer-Encoding: chunked`.
    // `read_post_body` is Content-Length-driven ONLY: a chunked body's
    // size lines would be read as the NEXT request (keep-alive desync).
    // Our clients never send chunked: refuse it (400) and close, on every
    // request, keeping the relay strictly L4.
    if super::http::request_is_chunked(&req) {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(
            &mut *stream,
            "400 Bad Request",
            "application/json",
            r#"{"error":"Transfer-Encoding: chunked is not supported; send a Content-Length-framed body"}"#,
        )
        .await;
        // Force-close: we cannot safely find the next request boundary in
        // a chunked stream we don't decode, so keep-alive is unsafe here.
        return DispatchOutcome::Done;
    }
    // Each security parameter at most once, on every door, before any gate.
    if super::http::refuse_repeated_key(&mut *stream, path_and_query).await {
        return DispatchOutcome::Done;
    }

    // Voice rooms §14.11: the native call engine's door to Sew. It carries a
    // call credential, not a K2 login, so it answers before K2's login and
    // method gates; its own allowlist and credential check run instead. Never
    // on an App's gateway link (the App's own container calling K2). An App's
    // public addresses never reach this dispatcher: their door is
    // `apps::voice_door`, on the App path.
    // 0.46.9 resumable transfers: the token door for an OS background
    // upload or download (`transfer_door`). It carries a transfer token,
    // not a K2 login, so it answers before K2's login and method gates.
    // Never on an App's gateway link; an App's public addresses reach it
    // through `apps::router` instead.
    if ingress != Ingress::App && crate::transfer_door::is_door(path_and_query) {
        let head_len = buf[..n].windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
        match head_len {
            Some(len) => {
                let head = String::from_utf8_lossy(&buf[..len]).into_owned();
                crate::transfer_door::serve(&mut *stream, &head, len).await
            }
            None => {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, "400 Bad Request", "application/json", r#"{"error":"incomplete request head"}"#).await;
            }
        }
        return DispatchOutcome::Done;
    }

    if ingress != Ingress::App && crate::voice::sew_lane::is_lane(path_and_query) {
        let head_len = buf[..n].windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
        match head_len {
            Some(len) => {
                let head = String::from_utf8_lossy(&buf[..len]).into_owned();
                crate::voice::sew_lane::serve(&mut *stream, &head, len, state.token.as_str()).await
            }
            None => {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, "400 Bad Request", "application/json", r#"{"error":"incomplete request head"}"#).await;
            }
        }
        return DispatchOutcome::Done;
    }

    // Runtime S14: a request on an App's gateway link passes the link's
    // gate (Host, no cookies, the App-facing route table, this link's App
    // pass) before anything else routes it. Every request of the
    // connection, keep-alive included.
    if ingress == Ingress::App {
        match crate::apps::gateway::gate(&req, method, path_and_query) {
            crate::apps::gateway::Gate::Continue => {}
            crate::apps::gateway::Gate::Answer { status, body } => {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(&mut *stream, status, "application/json", &body).await;
                return DispatchOutcome::Done;
            }
        }
    }

    // Phase 4.5: handle CORS preflight before the method allowlist.
    // The Tauri WebView origin (tauri://localhost or http://localhost:5173
    // in dev) is cross-origin relative to http://127.0.0.1:<port>, so
    // the browser sends an OPTIONS preflight before every POST. We
    // answer it with permissive CORS headers — token auth still
    // gates every real request, so `Access-Control-Allow-Origin: *`
    // adds no security risk and avoids hard-coding every possible
    // Tauri dev-server port.
    if method == "OPTIONS" {
        let _ = stream.read(&mut buf).await;
        super::http::send_cors_preflight(&mut *stream).await;
        return DispatchOutcome::Done;
    }

    // A tab passport's Codex call must come from that tab's conversation (+ agent_isolation::tcp_refusal).
    if let Some(body) = crate::session_token::tcp_refusal(path_and_query, bearer_token.as_deref(), &req, stream.peer_addr().ok()).await {
        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
        super::http::send_response(&mut *stream, "403 Forbidden", "application/json", &body).await;
        return DispatchOutcome::Done;
    }

    // G1 (HEAD half, PRD connect-login-edge-only §4.1): on the tunnel,
    // `HEAD /` and `HEAD /account` get the same 302 as GET in `edge` mode.
    // Must run before the method allowlist below, which 405s HEAD
    // everywhere. `any` / `off` / an unusable subdomain fall through to
    // that 405 exactly as before.
    if ingress.is_tunnel() && method == "HEAD" {
        let head_path = path_and_query.split_once('?').map(|(p, _)| p).unwrap_or(path_and_query);
        // A brand that isn't ours serves /account on its own host (the
        // target of its `/` redirect), so /account never redirects there.
        if head_path == "/" || (head_path == "/account" && !account_served_in_edge_mode()) {
            use k2_core::app_settings::ConnectLoginIngress as Mode;
            if k2_core::app_settings::load().connect_login_ingress() == Mode::Edge {
                if let Some(location) = tunnel_root_redirect_location() {
                    // `/?open=<site>` (a private site's sign-in button)
                    // carries the site's label, and only that.
                    let location = if head_path == "/" {
                        let q = path_and_query.split_once('?').map(|(_, q)| q).unwrap_or("");
                        super::sign_in_root::with_open(location, q)
                    } else {
                        location
                    };
                    let _ = stream.read(&mut buf).await;
                    super::http::send_redirect_close(&mut *stream, &location).await;
                    return DispatchOutcome::Done;
                }
            }
        }
    }

    // Most routes are GET. The POST allowlist is the route policy table
    // (`routes/route_policy.rs`, prd-remove-viewer-role-v1.md RV8): every
    // row with a POST floor, plus the `/v1` carve-outs. A non-GET hit on
    // any other path gets a clean 405.
    let is_post = method == "POST";
    let post_path = path_and_query.split_once('?').map(|(p, _)| p).unwrap_or(path_and_query);
    let post_allowed = super::route_policy::post_allowed(post_path);
    if method != "GET" && !(is_post && post_allowed) {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(
            &mut *stream,
            "405 Method Not Allowed",
            "application/json",
            r#"{"error":"method not allowed for this route"}"#,
        )
        .await;
        return DispatchOutcome::Done;
    }
    // 0.44.4 — no state change over GET. A GET to a POST-only route (or a
    // readable route's write form, `route_policy::GET_WRITE_PARAMS`) gets
    // 405 for EVERY caller, before auth and before any handler runs.
    if method == "GET" {
        let raw_query = path_and_query.split_once('?').map(|(_, q)| q).unwrap_or("");
        if super::route_policy::get_refused(post_path, raw_query) {
            // Consume the whole request (Content-Length framed, even a GET
            // body) so the keep-alive socket can answer the next one.
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            super::http::send_response(
                &mut *stream,
                "405 Method Not Allowed",
                "application/json",
                r#"{"error":"POST required"}"#,
            )
            .await;
            return if client_wants_close {
                DispatchOutcome::Done
            } else {
                DispatchOutcome::KeepAlive
            };
        }
    }

    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_and_query, ""),
    };
    // Copy out of the lossy Cow so we can consume the read buffer below
    // without extending the immutable borrow. Method must be owned too —
    // the CSRF gate below needs it after `req` is dropped.
    let path = path.to_string();
    let method = method.to_string();
    // Hosted web cookie auth (§2.3 / §9.2): fold Bearer / query / cookie
    // into a single effective `token=` query so every existing
    // `token_ok` / `extract_token` call site accepts the cookie without
    // a signature change. Preference: Bearer > ?token= > k2_session cookie.
    // `cookie_only` drives the CSRF gate below.
    let (query, cookie_only) = super::http::effective_auth_query(query, &req, request_secure);
    // 0.47.1 (session-end-reason-v1): every answer from here on to an ended
    // session's token can say why it ended.
    crate::session_end_stamp::note(&query);
    // Own the header blob for the CSRF gate (needs header re-check after
    // path is known) and for login web-mode detection.
    let headers_blob = req.to_string();
    drop(req);

    // 0.39.5 readiness gate. While the daemon is still completing
    // first-boot migrations (phase != ready) it has bound its port and
    // answers liveness + the /boot-status handshake — so the renderer's
    // ConnectionGate can SEE us booting and read our version — but every
    // real route returns 503 so no handler runs against half-migrated
    // state. This preserves the pre-0.39.5 "handlers always see migrated
    // state" invariant now that migrations run AFTER the listener binds.
    // See `crate::boot_status`.
    //
    // k2-ptyd S5: on a restart that kept agents (this boot adopts ptyd
    // sessions, or took the main listener back from ptyd), a real route
    // that arrives before ready first WAITS for ready (bounded,
    // `READY_WAIT`), then runs: the agents' `k2` calls queued in the
    // listener ptyd held reach this point while B1 is still adopting, and
    // complete instead of seeing a 503 window. Any other boot (first boot,
    // no ptyd) answers the migrating 503 at once, as before.
    if !crate::boot_status::is_ready()
        && !matches!(
            path.as_str(),
            "/ping" | "/health" | "/boot-status" | "/v1/jwks" | "/v1/chat/jwks"
        )
        && !(crate::ptyd_adopt::hold_until_ready()
            && crate::boot_status::wait_ready(crate::boot_status::READY_WAIT).await)
    {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(
            &mut *stream,
            "503 Service Unavailable",
            "application/json",
            r#"{"state":"migrating","error":"daemon is completing first-boot migrations"}"#,
        )
        .await;
        return DispatchOutcome::Done;
    }

    // 0.45.7: every mutating tunnel request is logged with its caller
    // BEFORE any gate, so a stop/start/config write in the field always
    // names who sent it (rejected ones included).
    if path.starts_with("/cli/tunnel/") {
        let caller = tunnel_route_caller(&query, state.token.as_str(), ingress);
        if let Some(line) = tunnel_route_audit_line(&method, &path, &caller) {
            k2_core::log_debug!("{line}");
        }
    }


    // Hosted web client Layer 0 (PRD §6.7 / §9.4): when the owner has shut
    // the browser door (`webClientEnabled=false`), reject data-plane
    // requests that look like the web SPA. `/boot-status` stays open so
    // the loader does not look dead. Distinct from REMOTE_SESSIONS_DISABLED.
    //
    // phone-web-off (2026-10-24): the wall blocks browsers, never a paired
    // Companion phone. A request whose Bearer / `?token=` is a live device
    // session (minted only by a redeemed pairing code, never by a password
    // login or a browser) passes even with the edge's `X-K2-Client: web`;
    // a cookie session never does. The phone's first sign-in,
    // `POST /cli/auth/device/pair`, stays open: the one-time code is the
    // credential. See `super::http::device_session_passes_web_wall`.
    // phone-web-off: a credential that is an ENDED device session gets one
    // clear answer on every route (403 `device_session_ended`), before the
    // web wall, so the phone re-pairs instead of retrying. Liveness, the
    // boot handshake and the pair redeem itself stay open.
    if !matches!(path.as_str(), "/ping" | "/health" | "/boot-status")
        && path != crate::connect_device_routes::PAIR
        && path != crate::connect_device_routes::PAIR_CHECK
    {
        if let Some(r) = super::http::device_session_ended_gate(&query, state.token.as_str()) {
            let _ = stream.read(&mut buf).await;
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            return DispatchOutcome::Done;
        }
    }

    if !k2_core::app_settings::load().web_client_enabled
        && (path.starts_with("/cli/") || path == "/events")
        && path != "/cli/skin/login"
        && path != "/cli/skin/logout"
        && path != crate::app_mobile_routes::REFRESH
        && path != "/cli/skin/password/reset"
        // Email Notifications' confirm and stop links (slice V): opened
        // from an email in any browser; the token is the credential.
        && !crate::email_notify::verify::is_public_page(&path)
        && path != crate::connect_device_routes::PAIR
        && path != crate::connect_device_routes::PAIR_CHECK
        // K2 Companion (2026-11-17): a login that must change its password
        // trades the temporary one for a ticket, and the ticket reaches
        // change-password only (see `connect_device_routes`).
        && path != crate::connect_device_routes::PASSWORD_TICKET
        && !(path == "/cli/auth/change-password"
            && super::http::change_ticket_passes_web_wall(cookie_only, &headers_blob))
        // App phone pairing (V20): belt and braces. A phone app's native
        // call never looks like the hosted web client; this keeps a first
        // contact through the edge working too.
        && path != crate::app_pairing::guest_routes::REDEEM
        && path != crate::app_pairing::guest_routes::CHECK
        && super::http::is_web_client_request(&headers_blob)
        && !super::http::device_session_passes_web_wall(&query, cookie_only)
    {
        if is_post && path == "/cli/auth/login" {
            // 0.46.18: a sign-in the wall refuses is in the access audit,
            // under the name it was for (never the password).
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                "login",
                &crate::connect_users_routes::login_body_username(&body),
                "web_client_disabled",
                ingress.as_str(),
                relay_client_ip(ingress, stream).map(|ip| ip.to_string()).unwrap_or_else(|| "-".to_string()),
                "web",
            ));
        } else {
            let _ = stream.read(&mut buf).await;
        }
        // 0.47.1: a password sign-in (a phone's, with or without `device`)
        // also gets plain words and where the pairing code is.
        let r = if is_post && path == "/cli/auth/login" {
            super::http::web_signin_disabled_response()
        } else {
            super::http::web_client_disabled_response()
        };
        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        return DispatchOutcome::Done;
    }

    // Hosted web CSRF: a cookie-only credential on any state-changing
    // method (any path) requires X-K2-Client: web (or X-K2-CSRF: web).
    // Query-token / Bearer callers (CLI, desktop, agents, app passes, API
    // keys) are unaffected. See `super::http::cookie_csrf_gate`.
    // Email Notifications' confirm and stop pages never read a cookie (the
    // link's token is the only credential), so a K2 cookie the browser
    // happens to hold doesn't put them behind either cookie gate.
    let cookie_gated = cookie_only && !crate::email_notify::verify::is_public_page(&path);
    if let Some(r) =
        super::http::cookie_csrf_gate(&method, &path, cookie_gated, &headers_blob)
    {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        return DispatchOutcome::Done;
    }

    // 0.44.4 Origin gate: EVERY cookie-only request — any method, GET and
    // every WebSocket upgrade included (/events, sessions events/subscribe/
    // grid/bytes, overlay, fs, activity, chat transcript, awareness, ops
    // stream) — must come from this server's own origin (same Host or
    // X-Forwarded-Host, `https://<label>.<zones.app>` for Host
    // `<label>.<zones.label>` when `<label>` is this box's own tunnel label
    // (app.k2.dev/k2.dev in brand k2, app.k5.dev/k5.dev in brand k5), or the Tauri webview).
    // A read with no Origin passes with `Sec-Fetch-Site: same-origin|none`
    // or none; a state-changing method with no Origin is refused (0.47.0:
    // browsers send Origin on every POST/PUT/PATCH/DELETE). Judged by
    // `Origin` / `Sec-Fetch-Site`, never by SameSite or `X-K2-Client`.
    // Refused BEFORE any upgrade or handler.
    // Rule 2 (the hosted web client's edge host) counts only this box's own
    // label; read only when the gate has a cookie to judge.
    let own_label = cookie_gated
        .then(|| k2_core::tunnel::config::load().ok().map(|c| c.subdomain.trim().to_ascii_lowercase()))
        .flatten()
        .filter(|l| !l.is_empty());
    if let Some(r) = super::http::cookie_origin_gate(cookie_gated, &method, &headers_blob, &forwarded, own_label.as_deref()) {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        return DispatchOutcome::Done;
    }

    // 0.46.0 App grace: an owner-token call a published `--cmd` service
    // makes is counted per (service, route) for `k2 app warnings`, and
    // refused when that service runs in clean mode (how an App runs,
    // opted into early). Linux attribution; a cheap check skips the rest.
    if ingress == Ingress::Loopback && !cookie_only && super::http::token_is_owner(&query, state.token.as_str()) {
        if let (Ok(peer), Ok(local)) = (stream.peer_addr(), stream.local_addr()) {
            // 0.47.1 W-B3: the owner token from inside an agent's session is
            // recorded in the walls record, never refused (no token kept).
            if crate::agent_walls_owner_token::worth_checking(peer) {
                crate::agent_walls_owner_token::on_owner_token_call(peer, local, &method, &path, &state.token).await;
            }
            if crate::apps::attribution::worth_checking(peer) {
                let p = path.clone();
                let verdict = crate::rt::spawn_blocking(move || crate::apps::attribution::owner_token_call(peer, local, &p))
                    .await
                    .unwrap_or(crate::apps::attribution::Verdict::NotAnApp);
                if let crate::apps::attribution::Verdict::Refuse { service_id, name } = verdict {
                    let _ = stream.read(&mut buf).await;
                    let body = crate::apps::attribution::refusal_body(&service_id, &name);
                    super::http::send_response(&mut *stream, "403 Forbidden", "application/json", &body).await;
                    return DispatchOutcome::Done;
                }
            }
        }
    }

    // K2 Cloud S1 — restricted must-change-password sessions. A live
    // connect-user session whose account is flagged `must_change_password`
    // may only reach whoami / change-password / logout (+ the public
    // login); everything else 403s with `password_change_required`. The
    // owner token and unauthenticated/unknown tokens pass straight
    // through to the normal per-route gates. ONE chokepoint here covers
    // the entire route match below (HTTP + WS upgrades) — see
    // `super::http::session_password_gate`.
    if let Some(r) =
        super::http::session_password_gate(&path, &query, state.token.as_str(), is_post)
    {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        return DispatchOutcome::Done;
    }

    // Route policy (prd-remove-viewer-role-v1.md RV9): ONE login-role
    // check for every `/cli/*` route, right after the must-change-password
    // gate. Acts only on a live Connect login session — the owner token,
    // agent passports, app passes, API keys, grant/stream tokens and
    // federation envelopes pass straight through to the per-route gates.
    // A login below the route's floor gets 403 `role_required`; a login
    // on a path missing from the table gets 404 `route_unclassified`.
    if let Some(r) =
        super::route_policy::role_gate(&method, &path, &query, state.token.as_str())
    {
        let _ = stream.read(&mut buf).await;
        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        return DispatchOutcome::Done;
    }
    // 0.46.20: every write into a live session this request makes acts
    // for its login when that is below Admin (`write_floor`).
    crate::session_origin::name_request(&[bearer_token.as_deref(), super::http::extract_token(&query)]);
    crate::cli_usage::note_tcp(&headers_blob, &query, state.token.as_str()).await;

    // A′ (app-mobile-access-v1, 0.46.3): the catalog is the wall for App
    // passes on the main port too. A live `k2skn_` pass on a route that is
    // not a catalog `app` row (or an App socket) is fenced: the one pass
    // resolver answers "no pass" for the rest of this request, so no arm
    // can act on it, while every answer keeps today's bytes. The link has
    // its own gate above. `K2_APP_PASS_GATE=off` = no fence.
    super::pass_gate::set_fenced(super::pass_gate::fences(ingress == Ingress::App, &method, &path, &query));

    // Files gate (0.46.20): Members' `/cli/fs/*` and `/cli/git/*` paths stay in workspaces (`crate::fs_scope`).
    if crate::fs_scope::gate_tcp(&mut *stream, &mut buf, &path, &query, state.token.as_str(), is_post).await {
        return DispatchOutcome::Done;
    }

    // Skin Host belt (slice 3): nested `skin.*` forwarded by Caddy is
    // Thread-only. Dual filter with the Caddy path-allow list — even a
    // Connect / owner token on this Host must not get grid, bytes,
    // terminal, login, or `/v1`. Overlay + `/cli/thread` pass through.
    if super::http::host_is_skin_front_door(&headers_blob) {
        if let Some(r) = crate::skin_routes::skin_host_forbidden(&path) {
            let _ = stream.read(&mut buf).await;
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            return DispatchOutcome::Done;
        }
    }

    // ── Tunnel ingress gate (PRD connect-login-edge-only §4.1, G1–G6) ──
    //
    // ONE chokepoint, before the route match, consulted ONLY when the
    // connection arrived through the tunnel-ingress listener. Loopback/LAN
    // are untouched (G5): the local `/account` page stays the self-host
    // rotation surface and the CLI/desktop/test paths never see this.
    //
    // - G1: `GET /` and `GET /account` (HEAD is handled above the 405
    //   guard) per `connectLoginIngress`:
    //     edge (default) → `302` to `https://<sub>.<zones.app>/`
    //       (`sign_in_root`: app.k2.dev in brand k2, app.k5.dev in brand
    //       k5; a brand that isn't ours, its own edge or page), `<sub>` =
    //       the CONFIGURED tunnel label (never the Host header — no open
    //       redirect). Unusable label / config load error → plain 404.
    //     any → fall through to the normal account-page arm (self-hosters).
    //     off → plain 404 + close.
    // - G2: `POST /cli/auth/login` per `connectLoginIngress`:
    //     edge (default) → the request must carry a valid `X-K2-Edge-Sig`
    //       (k2_core::edge_attest). Unattested → 404 with NO argon2 work and
    //       NO lockout mutation; the attestation failure reason is audited
    //       but the wire response is identical to "no header" (no oracle).
    //     any → pre-PRD behaviour (self-hosters not behind the K2 edge).
    //     off → always 404 on the tunnel (tokens + local login still work).
    // - G3/G4: every other route (change-password/logout/whoami, all
    //   token-bearing traffic, WS) is unchanged.
    //
    // A7: the header is read ONLY here and ONLY for this path. A
    // client-supplied `X-K2-Edge-Sig` on any other ingress/path is inert.
    //
    // `pre_read_body` carries the login body we had to read for the body
    // hash into the login arm below (the stream is consumed exactly once);
    // `attested` carries the verified envelope (kid + client ip) for the
    // audit record (G6).
    let mut pre_read_body: Option<Vec<u8>> = None;
    let mut attested: Option<k2_core::edge_attest::Attestation> = None;
    // 0.46.18: a hosted server's first owner login, claimed from the k2.dev
    // dashboard (`first_owner_claim`). Off the tunnel, another brand, no
    // hosted-claim marker or no dashboard signature: a plain 404, whoever
    // asks (the owner token and agents included). Only audited.
    if path == crate::first_owner_claim::PATH {
        let body = if is_post { super::http::read_post_body(&mut *stream, &mut buf).await } else { let _ = stream.read(&mut buf).await; Vec::new() };
        let header = super::http::extract_header(&headers_blob, k2_core::edge_attest::HEADER_NAME);
        let expected_sub = k2_core::tunnel::config::load().map(|c| c.subdomain.trim().to_ascii_lowercase()).unwrap_or_default();
        let opener = crate::first_owner_claim::Opener::here();
        let partner = !opener.ours;
        match crate::first_owner_claim::admit(ingress, is_post, &opener, header, &path, &body, &expected_sub, k2_core::edge_attest::now_unix()) {
            Ok(att) => {
                let via = format!("edge:{}", att.kid);
                let r = crate::rt::spawn_blocking(move || {
                    if partner {
                        crate::first_owner_claim::handle_partner(&body, &via)
                    } else {
                        crate::first_owner_claim::handle(&body, &via)
                    }
                })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            }
            Err(reason) => {
                crate::first_owner_claim::audit_refused(&body, &reason, ingress.as_str());
                super::http::send_plain_404_close(&mut *stream).await;
            }
        }
        return DispatchOutcome::Done;
    }
    if ingress.is_tunnel() {
        // Only GET reaches here for these paths: OPTIONS was answered and
        // HEAD/other methods were 405'd (or redirected) above, and POST to
        // `/` or `/account` is not allowlisted.
        if (path == "/" || path == "/account") && !is_post {
            use k2_core::app_settings::ConnectLoginIngress as Mode;
            match k2_core::app_settings::load().connect_login_ingress() {
                Mode::Any => { /* fall through to the account-page arm */ }
                // A brand that isn't ours, on a box with no app edge:
                // /account is the box's own page, where its `/` redirect
                // sends people. A sign-in there needs an edge attestation
                // it can't get, so the page says to use the app instead of
                // showing a password form that always fails (0.46.20).
                Mode::Edge if path == "/account" && account_served_in_edge_mode() => {
                    let _ = stream.read(&mut buf).await;
                    let html = crate::connect_users_routes::use_the_app_page_html();
                    super::http::send_response(&mut *stream, "200 OK", "text/html; charset=utf-8", &html).await;
                    return DispatchOutcome::Done;
                }
                Mode::Edge => {
                    let _ = stream.read(&mut buf).await;
                    match tunnel_root_redirect_location() {
                        Some(location) => {
                            // `/?open=<site>`: the site's label, and only that.
                            let location = if path == "/" { super::sign_in_root::with_open(location, &query) } else { location };
                            super::http::send_redirect_close(&mut *stream, &location).await
                        }
                        None => super::http::send_plain_404_close(&mut *stream).await,
                    }
                    return DispatchOutcome::Done;
                }
                Mode::Off => {
                    let _ = stream.read(&mut buf).await;
                    super::http::send_plain_404_close(&mut *stream).await;
                    return DispatchOutcome::Done;
                }
            }
        }
        if (path == "/cli/auth/login" || path == crate::connect_mfa::VERIFY) && is_post {
            use k2_core::app_settings::ConnectLoginIngress as Mode;
            // 0.47.2 M1: the second step of a sign-in meets the same
            // ingress rule as its password (`edge`: only with an edge
            // signature over its body).
            let gate_event = if path == crate::connect_mfa::VERIFY { "mfa-verify" } else { "login" };
            let mode = k2_core::app_settings::load().connect_login_ingress();
            match mode {
                Mode::Any => {
                    // G2 `any`: unattested logins keep the old behaviour
                    // (audited as ingress=tunnel). A login that DOES carry
                    // a valid edge attestation is treated as attested, as in
                    // `edge` mode: it keys on the signed IP and stays exempt
                    // from the LM4 anonymous-failure ceiling, so an
                    // unattested spray cannot lock out logins through the
                    // K2 edge. A bad or replayed attestation just falls
                    // back to unattested (no 404 in this mode).
                    let header = super::http::extract_header(
                        &headers_blob,
                        k2_core::edge_attest::HEADER_NAME,
                    );
                    if header.is_some_and(|h| !h.trim().is_empty()) {
                        let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let expected_sub = k2_core::tunnel::config::load()
                            .map(|c| c.subdomain.trim().to_ascii_lowercase())
                            .unwrap_or_default();
                        if let Ok(att) = k2_core::edge_attest::verify_with_host_hint(
                            header,
                            "POST",
                            &path,
                            &body,
                            &expected_sub,
                            None,
                            k2_core::edge_attest::now_unix(),
                        ) {
                            attested = Some(att);
                        }
                        pre_read_body = Some(body);
                    }
                }
                Mode::Off => {
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let user = crate::connect_users_routes::login_body_username(&body);
                    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                        gate_event,
                        &user,
                        "blocked_ingress",
                        ingress.as_str(),
                        relay_client_ip(ingress, stream).map(|ip| ip.to_string()).unwrap_or_else(|| "-".to_string()),
                        if web_client_header { "web" } else { "api" },
                    ));
                    super::http::send_response(
                        &mut *stream,
                        "404 Not Found",
                        "application/json",
                        r#"{"error":"not_found"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
                Mode::Edge => {
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let header = super::http::extract_header(
                        &headers_blob,
                        k2_core::edge_attest::HEADER_NAME,
                    );
                    // A4: the label this daemon is configured for. A load
                    // error or empty label means nothing can be attested.
                    let expected_sub = k2_core::tunnel::config::load()
                        .map(|c| c.subdomain.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    // Audit-only hint so a signature minted for ANOTHER
                    // customer's host is logged as `wrong_sub` (from the
                    // proxied Host's apex label), never affects the verdict.
                    let host_hint = super::http::extract_host(&headers_blob)
                        .and_then(|h| h.split(':').next())
                        .and_then(|h| h.split('.').next())
                        .map(str::to_string);
                    match k2_core::edge_attest::verify_with_host_hint(
                        header,
                        "POST",
                        &path,
                        &body,
                        &expected_sub,
                        host_hint.as_deref(),
                        k2_core::edge_attest::now_unix(),
                    ) {
                        Ok(att) => {
                            attested = Some(att);
                            pre_read_body = Some(body);
                        }
                        Err(e) => {
                            let user = crate::connect_users_routes::login_body_username(&body);
                            let outcome = match e {
                                k2_core::edge_attest::AttestError::Missing => {
                                    "blocked_ingress".to_string()
                                }
                                other => format!("bad_attest:{}", other.reason()),
                            };
                            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                                gate_event,
                                &user,
                                outcome,
                                ingress.as_str(),
                                relay_client_ip(ingress, stream).map(|ip| ip.to_string()).unwrap_or_else(|| "-".to_string()),
                                if web_client_header { "web" } else { "api" },
                            ));
                            super::http::send_response(
                                &mut *stream,
                                "404 Not Found",
                                "application/json",
                                r#"{"error":"not_found"}"#,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    }
                }
            }
        }
    }

    match path.as_str() {
        p if !ingress.is_tunnel() && crate::passport_routes::takes(p, is_post, &query, bearer_token.as_deref(), state.token.as_str()) => if !crate::passport_routes::serve_tcp(&mut *stream, &mut buf, is_post, p, &query, bearer_token.as_deref(), state.token.as_str()).await { return DispatchOutcome::Done; },
        // 0.47.2: the routes an agent may use itself (`agent_allow`).
        p if !ingress.is_tunnel() && crate::agent_allow::takes(p, is_post, &query, bearer_token.as_deref(), state.token.as_str()) => crate::agent_allow::serve_tcp(&mut *stream, &mut buf, is_post, p, &query, bearer_token.as_deref(), state.token.as_str()).await,
        // phone-web-off: the pairing link's landing page and the iOS
        // universal-link file. Static, no credential, not under /cli/ (so
        // never behind the web-access wall). See `crate::pair_page`.
        crate::pair_page::PAIR_PAGE => {
            let _ = stream.read(&mut buf).await;
            crate::pair_page::send_pair_page(&mut *stream).await;
        }
        crate::pair_page::AASA => {
            let _ = stream.read(&mut buf).await;
            crate::pair_page::send_aasa(&mut *stream).await;
        }
        p @ (crate::cli_usage::ROUTE | crate::cli_beta_routes::PATH) => crate::cli_beta_routes::serve_k5_tcp(p, &mut *stream, &mut buf, &query, state.token.as_str(), is_post).await,
        "/ping" => {
            let _ = stream.read(&mut buf).await;
            // Unauthenticated. Smallest liveness check. PRD boot-status-ghost
            // §2.4: a caller that would get the ghost `/boot-status` view
            // gets `k2-daemon` with no version; loopback, authed callers
            // and compat mode keep the banner.
            // Loopback (the local app's liveness poll) never reads settings.
            let view = if ingress == Ingress::Loopback {
                crate::boot_status::View::Full
            } else {
                crate::boot_status::view_for(
                    ingress,
                    super::http::extract_token(&query),
                    state.token.as_str(),
                    k2_core::app_settings::load().boot_status_public(),
                )
            };
            super::http::send_response(
                &mut *stream,
                "200 OK",
                "text/plain; charset=utf-8",
                crate::boot_status::ping_body(view),
            )
            .await;
        }
        "/health" => {
            // Unauthenticated liveness probe the behavior test suite polls
            // first, in the body shape src-tauri's agent_hooks server returns.
            // `degraded` while Threads refuse calls: no reason to a stranger.
            let _ = stream.read(&mut buf).await;
            super::http::send_response(
                &mut *stream,
                "200 OK",
                "application/json",
                crate::thread_store_watch::health_body(),
            )
            .await;
        }
        "/boot-status" => {
            let _ = stream.read(&mut buf).await;
            // 0.39.5: daemon-identity + readiness handshake. ConnectionGate
            // polls it to decide whether to mount the app against THIS
            // daemon; pre-0.39.5 daemons 404 it. See `crate::boot_status` +
            // `[[project_daemon_handshake_contract]]`.
            //
            // PRD boot-status-ghost (0.46.3): one route, three bodies.
            // Loopback or a valid credential (owner token, agent passport,
            // `k2sk_` owner/status key, unflagged Connect-login session,
            // folded from Bearer / `?token=` / cookie) → `full` (today's
            // body). Anyone else → `compat` (default) or `public` (ghost),
            // always 200, never 401/403. Never cached.
            let settings = k2_core::app_settings::load();
            let view = crate::boot_status::view_for(
                ingress,
                super::http::extract_token(&query),
                state.token.as_str(),
                settings.boot_status_public(),
            );
            let body = crate::boot_status::body_for(view, &settings);
            super::http::send_response_with_headers(
                &mut *stream,
                "200 OK",
                "application/json",
                &body,
                crate::boot_status::VIEW_HEADERS,
            )
            .await;
        }
        // GET / and GET /account — the ONLY browser-facing HTML the daemon
        // serves: a tiny self-contained self-service account page for
        // connect-users (log in → change password) reached at
        // `https://<sub>.k2.dev`. Unauthenticated to LOAD (it's a login
        // form); its fetches hit the token-gated /cli/auth/* routes.
        //
        // Safe to mount at bare `/`: the K2 app talks only to /cli/*, /ping,
        // /health, /boot-status, and the /events WS — never `/`, which
        // previously fell through to the 404 arm. POST/other methods to `/`
        // still 404 via the catch-all.
        "/" | "/account" if !is_post => {
            let _ = stream.read(&mut buf).await;
            let html = crate::connect_users_routes::account_page_html();
            super::http::send_response(
                &mut *stream,
                "200 OK",
                "text/html; charset=utf-8",
                &html,
            )
            .await;
        }
        "/status" => {
            let _ = stream.read(&mut buf).await;
            // Token-gated. Returns a small JSON blob describing the
            // daemon's state so the Tauri app can verify it's talking to
            // the right process. Not for a Voice & Chat only login (§5.2).
            if let Some(r) = super::route_policy::refuse_voice_chat_login(&query, state.token.as_str()) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let uptime_secs = state.started_at.elapsed().as_secs();
            let pid = std::process::id();
            // `instanceId` (0.40.48): same per-process id `/boot-status`
            // reports, for token-holding callers that already poll /status.
            let body = format!(
                r#"{{"version":"{}","uptime_secs":{},"pid":{},"port":{},"instanceId":"{}"{}}}"#,
                env!("CARGO_PKG_VERSION"),
                uptime_secs,
                pid,
                state.port,
                crate::boot_status::instance_id(),
                crate::thread_store_watch::status_member(),
            );
            super::http::send_response(&mut *stream, "200 OK", "application/json", &body).await;
        }
        "/hook/complete" => {
            // LEGACY agent-lifecycle hook (pre-S1 `notify.sh`; DA13). URL-
            // encoded query params carry paneId / tabId / eventType / token.
            // Kept for one release as evidence only; the current script
            // posts the full payload to `/hook/event` below.
            let _ = stream.read(&mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let req_token = params.get("token").cloned().unwrap_or_default();

            // COMPAT-58: remove in Phase 3 (owner-token deprecation).
            // LEGACY owner-token arm — unchanged. The owner token authorizes
            // a hook for ANY pane (it is the daemon-wide credential).
            let owner_ok = super::http::ct_eq_token(&req_token, &state.token);

            // #58 Phase 1 SCOPED arm — dual-accept with owner. A per-session
            // scoped token authorizes ONLY its own paneId: Bearer preferred
            // (kept out of logs/transcripts), falling back to `?token=`.
            // Same token, a different paneId → 403 (PRD §5 smoke #4).
            let scoped_ok = !owner_ok && {
                let presented = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(req_token.as_str());
                let req_pane = params.get("paneId").map(String::as_str).unwrap_or("");
                crate::session_token::scoped_hook_authorizes(presented, &path, req_pane)
            };

            if !owner_ok && !scoped_ok {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"Invalid or missing auth token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // DA13: only a live pane gets through (the whole owner check
            // a pid-less, payload-less hook allows).
            let body = crate::hook_ingest::legacy_complete(&params);
            super::http::send_response(&mut *stream, "200 OK", "application/json", body).await;
        }
        "/hook/event" => {
            // prd-daemon-activity-and-thread-working-v1 DA12: the full hook
            // payload from `notify.sh` (headers `X-K2-Pane`,
            // `X-K2-Agent-Pid`, `X-K2-Hook-Source`, …). POST only; body
            // ≤ 1 MiB. Every outcome but an auth failure is 204, so a hook
            // never blocks the agent; the owner check runs in `hook_ingest`.
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let hook_headers = k2_core::agent_hooks::envelope::HookHeaders::from_lookup(|n| {
                super::http::extract_header(&headers_blob, n)
            });
            let params = super::http::parse_params(&path, &query);
            let req_token = params.get("token").cloned().unwrap_or_default();
            let owner_ok = super::http::ct_eq_token(&req_token, &state.token);
            let scoped_ok = !owner_ok && {
                let presented = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(req_token.as_str());
                crate::session_token::scoped_hook_authorizes(presented, &path, &hook_headers.pane)
            };
            if !owner_ok && !scoped_ok {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"Invalid or missing auth token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body = match super::http::read_post_body_capped(
                &mut *stream,
                &mut buf,
                k2_core::agent_hooks::envelope::MAX_BODY_BYTES,
            )
            .await
            {
                Ok(b) => b,
                Err(refused) => {
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        r#"{"error":"hook body over 1 MiB"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let report = k2_core::agent_hooks::envelope::wants_report(|n| {
                super::http::extract_header(&headers_blob, n)
            });
            let verdict = crate::rt::spawn_blocking(move || {
                crate::hook_ingest::ingest(&hook_headers, &body)
            })
            .await;
            match (report, verdict) {
                // `k2 hooks emit` (GL45) asks for the verdict.
                (true, Ok(v)) => {
                    let body = serde_json::json!({ "verdict": v.as_str() }).to_string();
                    super::http::send_response(&mut *stream, "200 OK", "application/json", &body).await;
                }
                _ => {
                    super::http::send_response(&mut *stream, "204 No Content", "application/json", "")
                        .await
                }
            }
        }
        // prd-daemon-activity-and-thread-working-v1 DA17: re-run the hook
        // installer now (`k2 hooks install`), or remove K2's entries with
        // `{"remove":true}` / `remove=1` (`k2 hooks uninstall`). Returns the
        // pass (`skipped` when the install gate refuses). Owner or Admin.
        "/cli/hooks/install" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let truthy = |v: &str| matches!(v.trim(), "1" | "true" | "yes");
            let remove = serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("remove").and_then(serde_json::Value::as_bool))
                .unwrap_or_else(|| {
                    let mut params = super::http::parse_params(&path, &query);
                    params.extend(super::http::parse_form_body(&body));
                    params.get("remove").is_some_and(|v| truthy(v))
                });
            let run = crate::rt::spawn_blocking(move || {
                crate::hook_install::run_once(crate::hook_install::Trigger::Route, remove)
            })
            .await;
            match run {
                Ok(run) => {
                    let body = serde_json::to_string(&run).unwrap_or_else(|e| {
                        serde_json::json!({ "error": format!("serialize: {e}") }).to_string()
                    });
                    super::http::send_response(&mut *stream, "200 OK", "application/json", &body).await;
                }
                Err(e) => {
                    let body = serde_json::json!({ "error": format!("installer worker: {e}") }).to_string();
                    super::http::send_response(&mut *stream, "500 Internal Server Error", "application/json", &body).await;
                }
            }
        }
        // prd-daemon-activity-and-thread-working-v1 RL3: every activity
        // row + workspace rollup + `seq`, pulled by a client on socket
        // (re)open, daemon restart and `seq` gap. A plain read: owner
        // token or a live Connect login (Member). An app pass gets the
        // guest projection of one room with `activity:read` there (S8,
        // AP3). GET-only.
        // 0.46.7 Workbench (W2): this computer's sidecars for the Garden's
        // reach (`zen-sidecar-reach.ts`). GET, the owner token or a login.
        "/cli/workbench/agents" => {
            if is_post {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(&mut *stream, "405 Method Not Allowed", "application/json", r#"{"error":"GET required"}"#)
                    .await;
                return DispatchOutcome::Done;
            }
            let _ = stream.read(&mut buf).await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                super::http::send_response(&mut *stream, "403 Forbidden", "application/json", r#"{"error":"invalid or missing token"}"#)
                    .await;
                return DispatchOutcome::Done;
            }
            let r = crate::rt::spawn_blocking(crate::garden_data::workbench_rows::agents_route)
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/activity/snapshot" => {
            if is_post {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "405 Method Not Allowed",
                    "application/json",
                    r#"{"error":"GET required"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let _ = stream.read(&mut buf).await;
            let skin_pass = if super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) {
                let r = match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass) {
                    // Session passes defer the cap to the room (handler).
                    Some(pass) if pass.dispatcher_admits_cap(crate::skin_routes::ACTIVITY_READ) => Ok(pass),
                    Some(_) => Err(crate::skin_routes::missing_cap_response(crate::skin_routes::ACTIVITY_READ)),
                    None => Err(crate::skin_routes::revoked_skin_response()),
                };
                match r {
                    Ok(pass) => Some(pass),
                    Err(r) => {
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            let r = crate::rt::spawn_blocking(move || crate::activity_routes::handle_snapshot_gated(&params, skin_pass))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.45.5 app identity surface (`agent_identity_routes`): an App pass
        // reaches its rooms' agents (caps checked per room in the handler);
        // the owner token or a Connect login reaches any workspace. 0.46.1:
        // an agent's own passport reaches `/cli/agent/identity` for its own
        // workspace, color and picture only (`caller_from_passport`; a
        // sandboxed or API session is refused). A passport on
        // `/cli/agent/handle` is refused with a hint. A GET to
        // `/cli/agent/handle` was already refused (405) by the central
        // POST-only check.
        // Live docs (Markdown multiplayer v1, `docs/routes.rs`): the 4-way
        // caller resolver (vs-live MI8). An App pass is refused for now (the
        // App surface, K6); the owner token or a Connect login is a person;
        // an agent passport is the agent, on Loopback only (its session
        // lives on this machine; from a shell tab it is the person "via
        // terminal"); anything else 403. Refusals go out through
        // `send_response` so the permission wrapper can teach them (MI7).
        // The Live view's socket (`docs/live.rs`, plan L2), before the docs
        // family's HTTP arm. People only (the owner token or a Connect
        // login, `?token=` before the upgrade, as every client socket); an
        // App pass or an agent passport is refused before the upgrade.
        // The Live transport's auth probe after a failed dial: the socket's
        // auth and person-only checks over plain HTTP. GET only, no state.
        p if p == crate::docs::live::LIVE_CHECK_PATH => {
            let _ = stream.read(&mut buf).await;
            if !method.eq_ignore_ascii_case("GET") {
                let r = crate::cli_response::CliResponse::method_not_allowed();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let app_pass = super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token);
            let caller = crate::sidecar_routes::caller_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            match crate::docs::live::person_for(caller, app_pass) {
                Ok(_) => super::http::send_response(&mut *stream, "204 No Content", "application/json", "").await,
                Err(r) => super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await,
            }
            return DispatchOutcome::Done;
        }
        p if p == crate::docs::live::LIVE_WS_PATH => {
            let app_pass = super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token);
            let caller = crate::sidecar_routes::caller_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            match crate::docs::live::person_for(caller, app_pass) {
                Ok(person) => {
                    let params = super::http::parse_params(&path, &query);
                    // The credential `caller_from_tcp` took (query, then
                    // Bearer): the open socket keeps asking about it.
                    let presented = super::http::extract_token(&query).filter(|t| !t.is_empty()).or(bearer_token.as_deref()).unwrap_or_default();
                    let login = crate::socket_access::LoginCheck::new(presented.trim(), state.token.as_str());
                    crate::docs::live::serve(stream, params, person, login).await;
                }
                Err(r) => {
                    let _ = stream.read(&mut buf).await;
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                }
            }
            return DispatchOutcome::Done;
        }
        p if p.starts_with(crate::docs::routes::PREFIX) || p.starts_with(crate::board_file::routes::PREFIX) => {
            let is_board = p.starts_with(crate::board_file::routes::PREFIX);
            let presented = super::http::extract_token(&query);
            let passport = presented
                .filter(|s| !s.is_empty())
                .or_else(|| bearer_token.as_deref().map(str::trim).filter(|s| !s.is_empty()));
            let caller = if presented.is_some_and(k2_core::skin::is_skin_token) {
                Err(crate::docs::caller::app_pass_refused())
            } else if super::http::token_is_owner(&query, state.token.as_str()) {
                Ok(crate::docs::caller::owner())
            } else if let Some(user) = presented
                .filter(|t| !t.is_empty())
                .and_then(k2_core::connect_users::validate_session)
            {
                Ok(crate::docs::caller::login(&user))
            } else if let Some(v) = passport.and_then(|t| crate::session_token::require_hook(t, &path)) {
                if ingress == Ingress::Loopback {
                    crate::docs::caller::from_passport(&v.session_id, &v.principal)
                } else {
                    Err(crate::docs::caller::refusal(
                        "403 Forbidden",
                        "remote_passport",
                        "an agent's passport works only on this machine",
                    ))
                }
            } else {
                Err(crate::cli::CliResponse::forbidden())
            };
            let body = if is_post {
                let cap = if is_board { crate::board_file::routes::max_body(p) } else { crate::docs::routes::max_body(p) };
                match super::http::read_post_body_capped(&mut *stream, &mut buf, cap).await {
                    Ok(b) => b,
                    Err(refused) => {
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            r#"{"error":"too_large","message":"body over the limit"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let r = match caller {
                Err(r) => r,
                Ok(caller) => {
                    let params = super::http::parse_params(&path, &query);
                    let p_owned = path.to_string();
                    let method_owned = method.clone();
                    crate::rt::spawn_blocking(move || {
                        if is_board {
                            crate::board_file::routes::handle(&method_owned, &p_owned, &params, &body, &caller)
                        } else {
                            crate::docs::routes::handle(&method_owned, &p_owned, &params, &body, &caller)
                        }
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // The Org Chart (prd-org-chart-v1 §6.2): `/cli/organization/*`.
        // The owner token or a Connect login is a person (its role already
        // cleared the route floor); an agent passport is the agent, on
        // Loopback only; anything else 403. One handler for TCP and the
        // cell socket (`org_chart::routes::handle`), which answers 409
        // `org_chart_off` while the Org Chart is off. Refusals go out
        // through `send_response`, so the permission wrapper teaches them.
        p if p.starts_with(crate::org_chart::routes::PREFIX) => {
            let caller = crate::org_chart::caller::from_tcp(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
                ingress == Ingress::Loopback,
            );
            let body = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::org_chart::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::org_chart::routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let r = match caller {
                Err(r) => r,
                Ok(caller) => {
                    let params = super::http::parse_params(&path, &query);
                    let p_owned = path.to_string();
                    let method_owned = method.clone();
                    crate::rt::spawn_blocking(move || {
                        crate::org_chart::routes::handle(&method_owned, &p_owned, &params, &body, &caller)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/agent/identity" | "/cli/agent/handle" => {
            let presented = super::http::extract_token(&query);
            let passport = presented
                .filter(|s| !s.is_empty())
                .or_else(|| bearer_token.as_deref().map(str::trim).filter(|s| !s.is_empty()));
            let caller = if presented.is_some_and(k2_core::skin::is_skin_token) {
                match presented.and_then(crate::apps::gateway::resolve_pass) {
                    Some(pass) => Ok(crate::agent_identity_routes::Caller::App(pass)),
                    None => Err(crate::skin_routes::revoked_skin_response()),
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                let actor = super::http::actor_label(&query, state.token.as_str(), bearer_token.as_deref())
                    .unwrap_or_else(|| "owner".to_string());
                Ok(crate::agent_identity_routes::Caller::Owner { actor })
            } else if let Some(v) = passport.and_then(|t| crate::session_token::require_hook(t, &path)) {
                // An agent's session lives on this machine: its passport
                // arriving over the LAN, the tunnel or an App link is not
                // that agent.
                if ingress == Ingress::Loopback {
                    crate::agent_identity_routes::caller_from_passport(&v.session_id, &v.principal)
                } else {
                    Err(crate::agent_identity_routes::remote_passport())
                }
            } else if path == crate::agent_identity_routes::HANDLE_PATH
                && passport.and_then(crate::session_token::validate_hook).is_some()
            {
                Err(crate::agent_identity_routes::agent_cannot_rename())
            } else {
                Err(crate::cli::CliResponse::forbidden())
            };
            let caller = match caller {
                Ok(c) => c,
                Err(r) => {
                    if is_post {
                        let _ = super::http::read_post_body_capped(
                            &mut *stream,
                            &mut buf,
                            crate::agent_identity_routes::MAX_BODY,
                        )
                        .await;
                    } else {
                        let _ = stream.read(&mut buf).await;
                    }
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            };
            let body = if is_post {
                match super::http::read_post_body_capped(
                    &mut *stream,
                    &mut buf,
                    crate::agent_identity_routes::MAX_BODY,
                )
                .await
                {
                    Ok(b) => b,
                    Err(refused) => {
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            r#"{"error":"too_large","message":"body over the limit"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let params = super::http::parse_params(&path, &query);
            let p_owned = path.to_string();
            let method_owned = method.clone();
            let r = crate::rt::spawn_blocking(move || {
                crate::agent_identity_routes::handle(&method_owned, &p_owned, &params, &body, caller)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response_with_headers(
                &mut *stream,
                r.status,
                r.content_type,
                &r.body,
                &crate::agent_identity_routes::extra_headers(&r),
            )
            .await;
        }
        // Session Stream WS subscribe endpoint (0.34.0 Phase 2).
        // Lives on a /cli/ path but routes to the WS handler rather
        // than crate::cli::dispatch because it's an HTTP upgrade, not a
        // JSON request. Branch must precede the generic /cli/
        // catchall below or the dispatch would swallow it.
        "/cli/sessions/subscribe" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            if let Some(r) = crate::session_origin::stream_gate_params(super::http::extract_token(&query), &params) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            crate::sessions_ws::serve_session_subscribe_connection(
                stream,
                params,
                state.token.to_string(),
            )
            .await;
            // WS handler took read/write semantics for the upgraded
            // connection's lifetime. Don't loop — close the dispatch.
            return DispatchOutcome::Done;
        }
        // Canvas Plan Phase 2: raw-byte stream subscribe. Parallel
        // to /cli/sessions/subscribe but streams PTY bytes as
        // binary WS frames for clients running their own vte.
        "/cli/sessions/bytes" => {
            // Auth: the owner/connect-user token (token_ok) OR a P3b per-session
            // STREAM token scoped to EXACTLY this request's `?session=` (so an
            // external /v1/sandboxes caller streams with the per-session token,
            // never the API key — which is NOT token_ok and NOT in the stream
            // registry, so it is rejected here). Skin `k2skn_` passes are
            // NEVER a terminal room — 403 loud, even if Caddy is bypassed.
            if super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) {
                let _ = stream.read(&mut buf).await;
                let r = crate::skin_routes::skin_terminal_forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str())
                && !crate::stream_token::query_authorizes(&query)
            {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            if let Some(r) = crate::session_origin::stream_gate_params(super::http::extract_token(&query), &params) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            crate::sessions_bytes_ws::serve_session_bytes_connection(
                stream,
                params,
                state.token.to_string(),
            )
            .await;
            return DispatchOutcome::Done;
        }
        // Mobile dev (prd-mobile-dev-v1 §7, M-A4, 0.46.6): the live device
        // stream. People only: the owner token or a Connect login (the
        // handler re-checks it every 5 s). App passes, API keys and agent
        // passports are refused before the upgrade; agents read the tree.
        "/cli/sim/stream" => {
            let caller = crate::sidecar_routes::caller_from_tcp("/cli/sim/stream", &query, bearer_token.as_deref(), state.token.as_str());
            if !matches!(caller, crate::sidecar_routes::Caller::Owner | crate::sidecar_routes::Caller::Login { .. }) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    concat!(r#"{"error":{"code":"forbidden","hint":"the device stream is for people (the owner or a login); agents use "#, cli_name!(), r#" sim tree and screenshot"},"code":"forbidden"}"#),
                )
                .await;
                return DispatchOutcome::Done;
            }
            let token = super::http::extract_token(&query)
                .map(str::to_string)
                .or_else(|| bearer_token.clone())
                .unwrap_or_default();
            let params = super::http::parse_params(&path, &query);
            // The rate table's key (fix 2): LAN may go to 60 fps for H.264,
            // Connect and App links keep the remote rates.
            let path = match ingress {
                Ingress::Loopback => k2_core::sim::stream::ViewerPath::Local,
                Ingress::Lan => k2_core::sim::stream::ViewerPath::Lan,
                Ingress::Tunnel { .. } | Ingress::App => k2_core::sim::stream::ViewerPath::Tunnel,
            };
            let viewer = crate::sim_stream_ws::Viewer { caller, token, path };
            crate::sim_stream_ws::serve(stream, params, viewer, state.token.to_string()).await;
            return DispatchOutcome::Done;
        }
        // Remote desktop (prd-remote-desktop-tab-v1 §4–§6, D6): this
        // machine's screen on the stream engine. Only a single-use ticket
        // from POST /cli/desktop/ticket (a Connect login) opens it; the
        // handler's gate refuses everything else before the upgrade.
        "/cli/desktop/stream" => {
            let params = super::http::parse_params(&path, &query);
            let ingress = ingress.for_desktop(peer_ip(stream));
            let path = match ingress {
                Ingress::Loopback => k2_core::sim::stream::ViewerPath::Local,
                Ingress::Lan => k2_core::sim::stream::ViewerPath::Lan,
                Ingress::Tunnel { .. } | Ingress::App => k2_core::sim::stream::ViewerPath::Tunnel,
            };
            let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
            let req = crate::desktop::stream::StreamReq { params, ingress: ingress.as_str().to_string(), path, ip, owner_token: state.token.to_string() };
            crate::desktop::stream::serve(stream, req).await;
            return DispatchOutcome::Done;
        }
        // Kessel (A3): grid snapshot + delta WS endpoint.
        // Serves one Tauri thin client per session. Single-subscriber
        // by design. See `.k2/prds/alacritty-v2.md`.
        "/cli/sessions/grid" => {
            // Auth: the owner/connect-user token (token_ok) OR a P3b per-session
            // STREAM token scoped to EXACTLY this request's `?session=` (the
            // external /v1/sandboxes caller streams with the per-session token;
            // the API key is NEVER accepted here — it fails both checks).
            // Skin `k2skn_` passes never ride grid — 403 loud (S6).
            if super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) {
                let _ = stream.read(&mut buf).await;
                let r = crate::skin_routes::skin_terminal_forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str())
                && !crate::stream_token::query_authorizes(&query)
            {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            if let Some(r) = crate::session_origin::stream_gate_params(super::http::extract_token(&query), &params) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            crate::sessions_grid_ws::serve_session_grid_connection(
                stream,
                params,
                state.token.to_string(),
            )
            .await;
            return DispatchOutcome::Done;
        }
        // 0.38.0 Commit 4: daemon-authoritative session lifecycle
        // stream. Pushes `session_added`/`session_removed` JSON
        // frames to subscribers whose `path=` matches the affected
        // session's cwd. Renderer + mobile companion consume the
        // same wire format. See `.k2/prds/daemon-authoritative-tabs.md`.
        p if p == crate::overlay_ws::OVERLAY_WS_PATH => {
            // Skin tokens are a third class: NOT token_ok. Overlay WS accepts
            // a live `k2skn_` pass with thread:read; chatterlog frames are
            // filtered in the handler. Revoked/unknown skin prefix → 401.
            let skin_ws = if super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token)
            {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass)
                        if pass.dispatcher_admits_any(&[crate::skin_routes::THREAD_READ, crate::skin_routes::TICKETS_READ]) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::THREAD_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            // Thread push S4 (TP16): the login behind this socket, so its
            // `viewing` frames quiet that person's pushes. App guests: none
            // here; the overlay handler keys their frames by the pass's
            // person key, `guest:<principalId>` (TA-23).
            let viewer_login = if skin_ws.is_some() {
                None
            } else if super::http::token_is_owner(&query, state.token.as_str()) {
                Some("owner".to_string())
            } else {
                super::http::extract_token(&query).and_then(k2_core::connect_users::validate_session)
            };
            // 0.46.3: the guest's raw pass, re-resolved on every frame of
            // its counts-only ear.
            let skin_raw = skin_ws
                .as_ref()
                .and_then(|_| super::http::extract_token(&query))
                .map(str::to_string);
            // An open login socket follows its token (live-access S1a).
            let login = skin_ws.is_none().then(|| crate::socket_access::LoginCheck::from_query(&query, state.token.as_str()));
            crate::overlay_ws::serve_overlay_events_connection(stream, params, skin_ws, skin_raw, viewer_login, login).await;
            return DispatchOutcome::Done;
        }
        // Live access (0.46.8): `me.events`, "this pass's access changed, read
        // me.get again". Any live pass, a roomless one too. Never an owner or
        // login socket.
        p if p == crate::access_live::ME_EVENTS_PATH => {
            if !crate::access_live::enabled() {
                let _ = stream.read(&mut buf).await;
                let r = crate::access_live::me_events_off();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let token = super::http::extract_token(&query).filter(|t| k2_core::skin::is_skin_token(t)).map(str::to_string);
            let Some(token) = token else {
                let _ = stream.read(&mut buf).await;
                let r = crate::access_live::me_events_forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let Some(pass) = crate::apps::gateway::resolve_pass(&token) else {
                let _ = stream.read(&mut buf).await;
                let r = crate::skin_routes::revoked_skin_response();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            crate::access_live::serve_me_events(stream, params, pass, token).await;
            return DispatchOutcome::Done;
        }
        // 0.46.3 App project chat: `project.events`, one project's live
        // lines for a pass (the handler checks the project before the
        // upgrade and on every frame). Never an owner or login socket:
        // they read project lines on `/events`.
        p if p == crate::apps::project_chat::EVENTS_WS_PATH => {
            let token = super::http::extract_token(&query).filter(|t| k2_core::skin::is_skin_token(t)).map(str::to_string);
            let Some(token) = token else {
                let _ = stream.read(&mut buf).await;
                let r = crate::apps::project_chat::forbidden(p);
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let Some(pass) = crate::apps::gateway::resolve_pass(&token) else {
                let _ = stream.read(&mut buf).await;
                let r = crate::skin_routes::revoked_skin_response();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            crate::apps::project_chat::serve_events_connection(stream, params, pass, token).await;
            return DispatchOutcome::Done;
        }
        // app-room-stream (0.46.3): one Thread stream across every room the
        // caller may read, beside the per-room overlay socket above. An App
        // pass (`?token=` or `Authorization: Bearer`) with `thread:read`
        // admitted at the door (each room is checked in the handler, on
        // every frame), or a login. Passports and everything else: 403.
        p if p == crate::room_stream_ws::ROOM_STREAM_WS_PATH => {
            let presented = super::http::extract_token(&query)
                .map(str::to_string)
                .or_else(|| bearer_token.clone());
            let viewer = match presented.as_deref() {
                Some(raw) if k2_core::skin::is_skin_token(raw) => {
                    match crate::apps::gateway::resolve_pass(raw) {
                        Some(pass) if pass.dispatcher_admits_cap(crate::skin_routes::THREAD_READ) => {
                            crate::room_stream_ws::Viewer::Guest { raw: raw.to_string() }
                        }
                        Some(_) => {
                            let _ = stream.read(&mut buf).await;
                            let r = crate::skin_routes::missing_cap_response(crate::skin_routes::THREAD_READ);
                            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                            return DispatchOutcome::Done;
                        }
                        None => {
                            let _ = stream.read(&mut buf).await;
                            let r = crate::skin_routes::revoked_skin_response();
                            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                            return DispatchOutcome::Done;
                        }
                    }
                }
                _ if super::http::token_ok(&query, state.token.as_str()) => crate::room_stream_ws::Viewer::Login {
                    // Permission cards are projected for this person (rev 3.1 §4.2).
                    login: read_person_login(&query, bearer_token.as_deref(), state.token.as_str()),
                },
                _ => {
                    let _ = stream.read(&mut buf).await;
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        r#"{"error":"invalid or missing token"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let params = super::http::parse_params(&path, &query);
            let login = matches!(viewer, crate::room_stream_ws::Viewer::Login { .. })
                .then(|| crate::socket_access::LoginCheck::from_query(&query, state.token.as_str()));
            crate::room_stream_ws::serve_room_stream_connection(stream, params, viewer, login).await;
            return DispatchOutcome::Done;
        }
        p if p == crate::fs_events_ws::FS_EVENTS_WS_PATH => {
            // Dedicated files WS. Never `/cli/sessions/events`. Skin: live
            // `k2skn_` + files:read; rooms 403 before accept_async in the
            // handler. Missing workspace= is 400 in the handler. Owner/Connect
            // token_ok still requires workspace=.
            let skin_ws = if super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token)
            {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::FILES_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::FILES_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            let login = skin_ws.is_none().then(|| crate::socket_access::LoginCheck::from_query(&query, state.token.as_str()));
            let skin_raw = skin_ws.as_ref().and_then(|_| super::http::extract_token(&query)).map(str::to_string);
            crate::fs_events_ws::serve_fs_events_connection(stream, params, skin_ws, skin_raw, login).await;
            return DispatchOutcome::Done;
        }
        p if p == crate::activity_events_ws::ACTIVITY_EVENTS_WS_PATH => {
            // Agent-working socket. Not `/cli/sessions/events`. Skin: live
            // `k2skn_` + activity:read. Session tokens pass
            // `dispatcher_admits_cap`; the handler checks the room, then
            // `activity:read`, and 403s before upgrade. Owner/Connect
            // token_ok still requires workspace=.
            let skin_ws = if super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token)
            {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    // AH29: activity:read, heartbeats:read or (0.43.3)
                    // tickets:read opens the socket; each frame checks
                    // its own cap.
                    Some(pass)
                        if pass.dispatcher_admits_any(
                            &crate::activity_events_ws::SOCKET_CAPS,
                        ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::activity_events_ws::SOCKET_CAPS_TEXT,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            let login = skin_ws.is_none().then(|| crate::socket_access::LoginCheck::from_query(&query, state.token.as_str()));
            let skin_raw = skin_ws.as_ref().and_then(|_| super::http::extract_token(&query)).map(str::to_string);
            crate::activity_events_ws::serve_activity_events_connection(stream, params, skin_ws, skin_raw, login)
                .await;
            return DispatchOutcome::Done;
        }
        "/cli/sessions/events" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            crate::session_events_ws::serve_session_events_connection(
                stream,
                params,
                state.token.to_string(),
            )
            .await;
            return DispatchOutcome::Done;
        }
        // Awareness Bus endpoints (0.34.0 Phase 3).
        // `/cli/awareness/publish` — POST JSON body → egress::deliver
        // `/cli/awareness/subscribe` — WS, streams bus signals out
        "/cli/awareness/publish" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::awareness_ws::handle_publish(&body_bytes);
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        "/cli/awareness/subscribe" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Token already validated above; pass it through for the
            // 5s re-auth heartbeat (Part 1a). `extract_token` returns the
            // raw `?token=` value the upgrade was authorized with.
            let token = super::http::extract_token(&query)
                .unwrap_or_default()
                .to_string();
            crate::awareness_ws::serve_awareness_subscribe_connection(
                stream,
                token,
                state.token.to_string(),
            )
            .await;
            return DispatchOutcome::Done;
        }
        // Observability / Agent-Ops fan-in stream (Phase C of
        // `.k2/prds/prd-observability-agent-ops.md`). WS, read-only:
        // multiplexes the existing `session_events` broadcast + the
        // awareness bus onto ONE socket, tagged by source, so the agent-ops
        // pane subscribes once. NOT in `post_allowed` — GET WS, same shape
        // as `/cli/awareness/subscribe`.
        "/cli/ops/stream" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Token already validated above; pass it through for the 5s
            // re-auth heartbeat (same as `/cli/awareness/subscribe`).
            let token = super::http::extract_token(&query)
                .unwrap_or_default()
                .to_string();
            crate::ops_stream_ws::serve_ops_stream_connection(
                stream,
                token,
                state.token.to_string(),
            )
            .await;
            return DispatchOutcome::Done;
        }
        // POST /cli/sessions/v2/spawn — Kessel find-or-spawn
        // (A4). Parallel to /cli/sessions/spawn but produces a
        // DaemonPtySession (registered in v2_session_map) instead
        // of a SessionStreamSession. Idempotent on agent_name: same
        // name → same session, suitable for remount reattach.
        "/cli/sessions/v2/spawn" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // R8: the body's env is owner-set only for the owner token or an
            // Owner/Admin login (a Member may spawn, not resolve the owner's refs).
            let owner_set_env = super::http::token_is_owner_or_admin(&query, state.token.as_str());
            // Folder trust: a card this spawn raises names the person who
            // opened the tab, not the folder's agent (review round 2 Low).
            let person = if super::http::token_is_owner(&query, state.token.as_str()) {
                Some(concat!("A ", product_name!(), " tab you opened").to_string())
            } else {
                super::http::extract_token(&query)
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|user| format!("{user}'s {} tab", k2_core::brand::PRODUCT_NAME))
            };
            let opener = crate::session_origin::opener_of(super::http::extract_token(&query), state.token.as_str());
            let result = crate::folder_trust::with_person(person, || {
                // 0.46.20: a new shell is the owner's and Admins' (a
                // Member starts only an agent CLI; the same role test).
                crate::v2_spawn::handle_v2_spawn_opened(&body_bytes, owner_set_env, crate::session_origin::below_admin_login(super::http::extract_token(&query)), opener.clone())
            });
            // A v2 spawn says `reused` when it reattached; anything else is new.
            crate::session_origin::note_person_spawn(result.status, &result.body, opener.as_deref(), crate::session_origin::Door::V2Spawn, true);
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/sessions/v2/close — explicit teardown of a v2
        // session. Called only from `tabs.ts::removeTab` (A6).
        "/cli/sessions/v2/close" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/sessions/v2/close", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let result = crate::v2_spawn::handle_v2_close(&body_bytes);
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/sessions/v2/refresh — sidecar refresh. Kill + resume
        // the tab-row provider session under the sidecar spawn lock.
        // Not close, and not pinned ensure-pinned-chat.
        "/cli/sessions/v2/refresh" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/sessions/v2/refresh", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let result = crate::v2_spawn::handle_v2_refresh(&body_bytes);
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/workspace/ensure-pinned-chat — K2SO 0.39.39
        // daemon-owned pinned-chat session lifecycle (decision D1:
        // ONE idempotent endpoint). Body: {project, forceRespawn?}.
        // Resolves the canonical Claude argv via resume_chat, then
        // find-or-spawns under the bare-`<project_id>` canonical key
        // (atomic allocate+register closes the #682 dup-`--session-id`
        // race). ADDED alongside resume-chat-args / v2/spawn /
        // set-chat-session — none of those are removed (the renderer
        // keeps its current path until a later capability-gated cutover).
        //
        // Auth: owner OR connect-user session (token_ok), OR skin
        // `thread:read` find-only (workspace handle; never spawn).
        // Method gate: explicit require_post (the top-level
        // dispatch lets a GET through on POST-allowlisted routes; see
        // feedback_post_only_route_guards).
        "/cli/workspace/ensure-pinned-chat" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::THREAD_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::THREAD_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let resp = crate::rt::spawn_blocking(move || {
                crate::pinned_chat::handle_ensure_pinned_chat_gated(&body_bytes, skin_pass)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/workspace/swap-canonical — replace the pinned chat
        // with a never-chatted session of another harness and send the
        // transcript handoff into it. Body:
        // {project, provider, mode?, notes?}.
        //
        // Auth (classified like `k2 sidecar`): owner token, a Connect
        // login (role floor Member in route_policy), or a K2 session
        // passport. An agent passport may swap only its own workspace,
        // and its handoff is stamped as from that agent. App passes, API
        // keys, and API cells are refused (skin guests cannot kill the
        // canonical PTY).
        "/cli/workspace/swap-canonical" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let caller = crate::sidecar_routes::caller_from_tcp(
                "/cli/workspace/swap-canonical",
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            if matches!(
                caller,
                crate::sidecar_routes::Caller::WrongCredential
                    | crate::sidecar_routes::Caller::Invalid
            ) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let r = crate::pinned_chat::handle_swap_canonical(&[], &caller, ingress.as_str());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            // Notes are capped at 32,000 characters downstream; 256 KiB
            // covers that in any UTF-8 plus the JSON around it.
            let body_bytes = match super::http::read_post_body_capped(
                &mut *stream,
                &mut buf,
                crate::pinned_chat::SWAP_CANONICAL_MAX_BODY,
            )
            .await
            {
                Ok(b) => b,
                Err(refused) => {
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        r#"{"error":{"code":"body_too_large","hint":"swap-canonical bodies are at most 256 KiB"},"swapped":false}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let ingress_label = ingress.as_str().to_string();
            let (tab_query, tab_bearer) = (query.clone(), bearer_token.clone());
            let resp = crate::rt::spawn_blocking(move || {
                // A K2 shell tab: the person who opened it stamps the handoff.
                let tab = crate::session_origin::tab_of_tcp(&caller, &tab_query, tab_bearer.as_deref());
                crate::pinned_chat::handle_swap_canonical_as(&body_bytes, &caller, tab.as_ref(), &ingress_label)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/agent/harness — `k2 agent harness <workspace> <harness>`
        // (0.46.6): move a pinned chat to another harness. Body
        // {workspace, harness, mode?, notes?, dryRun?}. Classified like
        // swap-canonical; an agent passport is refused with
        // `harness_needs_person` (taught as a permission card).
        crate::agent_harness::ROUTE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let caller = crate::sidecar_routes::caller_from_tcp(
                crate::agent_harness::ROUTE,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            if matches!(
                caller,
                crate::sidecar_routes::Caller::WrongCredential
                    | crate::sidecar_routes::Caller::Invalid
            ) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let r = crate::agent_harness::handle(&[], &caller, ingress.as_str());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = match super::http::read_post_body_capped(
                &mut *stream,
                &mut buf,
                crate::agent_harness::MAX_BODY,
            )
            .await
            {
                Ok(b) => b,
                Err(refused) => {
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        r#"{"error":{"code":"body_too_large","hint":"agent harness bodies are at most 256 KiB"},"switched":false}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let ingress_label = ingress.as_str().to_string();
            let (tab_query, tab_bearer) = (query.clone(), bearer_token.clone());
            let resp = crate::rt::spawn_blocking(move || {
                // A K2 shell tab: the person who opened it stamps the handoff.
                let tab = crate::session_origin::tab_of_tcp(&caller, &tab_query, tab_bearer.as_deref());
                crate::agent_harness::handle_as(&body_bytes, &caller, tab.as_ref(), &ingress_label)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/agent/refresh — `k2 agent refresh [<workspace>]` (0.46.8):
        // a new pinned chat on the same harness that carries on from this
        // one. Body {workspace?, notes?, mode?, dryRun?}. Classified like
        // /cli/agent/harness; an agent passport needs its workspace's switch,
        // or gets `chat_refresh_needs_person` (taught as a permission card).
        crate::chat_refresh::ROUTE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let caller = crate::sidecar_routes::caller_from_tcp(
                crate::chat_refresh::ROUTE,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            if matches!(
                caller,
                crate::sidecar_routes::Caller::WrongCredential
                    | crate::sidecar_routes::Caller::Invalid
            ) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let r = crate::chat_refresh::handle(&[], &caller, ingress.as_str());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = match super::http::read_post_body_capped(
                &mut *stream,
                &mut buf,
                crate::chat_refresh::MAX_BODY,
            )
            .await
            {
                Ok(b) => b,
                Err(refused) => {
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        r#"{"error":{"code":"body_too_large","hint":"agent refresh bodies are at most 256 KiB"},"refreshed":false}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let ingress_label = ingress.as_str().to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::chat_refresh::handle(&body_bytes, &caller, &ingress_label)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/tunnel/start — K2 Connect tunnel.
        //
        // Spawns/supervises the `frpc` child that dials the hosted frps
        // server, exposing THIS daemon at https://<user>.k2.dev. The
        // optional `subdomain` query param overrides the stored config's
        // requested label; the live daemon port (`state.port`) is the
        // exposed `localPort` when the config doesn't pin one.
        //
        // Method gate: explicit `require_post` — the top-level dispatch
        // lets a GET through on POST-allowlisted routes, and we must
        // never let a curl GET launch a tunnel (see
        // feedback_post_only_route_guards).
        "/cli/tunnel/start" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // OWNER-ONLY (K2SO #617): starting the tunnel exposes the
            // host's daemon publicly. A connect-user (who reaches the
            // daemon THROUGH the tunnel) must never control it. Strict
            // `require_owner` — a connect-user session token is rejected.
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            // No JSON body — params ride the query string. Drain to flush.
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let subdomain = params
                .get("subdomain")
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty());
            let daemon_port = state.port;
            let result = crate::rt::spawn_blocking(move || {
                k2_core::tunnel::start_tunnel(subdomain, daemon_port)
            })
            .await
            .unwrap_or_else(|e| Err(format!("worker join: {e}")));
            let resp = match result {
                Ok(status) => {
                    // #675.5 — connector transitioned to running; push the
                    // new status onto the session-events spine so the
                    // renderer can drop its `/cli/tunnel/status` poll
                    // (CompanionSection.tsx).
                    let _ = crate::session_events::emit(
                        crate::session_events::SessionEvent::TunnelStatusChanged {
                            running: status.running,
                            public_url: status.public_url.clone(),
                        },
                    );
                    crate::cli::CliResponse::ok_json(
                        serde_json::to_string(&status)
                            .unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}")),
                    )
                }
                Err(e) => crate::cli::CliResponse::bad_request(e),
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/tunnel/stop — stop the supervised frpc child.
        "/cli/tunnel/stop" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // OWNER-ONLY (K2SO #617): same rationale as /cli/tunnel/start
            // — a connect-user must not tear down the host's tunnel.
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let reason = format!(
                "POST /cli/tunnel/stop by {}",
                tunnel_route_caller(&query, state.token.as_str(), ingress)
            );
            let resp = match k2_core::tunnel::stop_tunnel(&reason) {
                Ok(()) => {
                    // Honest post-stop status: re-read from the connector
                    // (reap always runs on stop; status should be stopped).
                    // Emit TunnelStatusChanged from the real status so
                    // clients never see a synthetic "running:false" that
                    // disagrees with tunnel_status().
                    let st = k2_core::tunnel::tunnel_status();
                    let _ = crate::session_events::emit(
                        crate::session_events::SessionEvent::TunnelStatusChanged {
                            running: st.running,
                            public_url: st.public_url.clone(),
                        },
                    );
                    // Keep `ok` for existing clients; add `running` so
                    // callers can confirm the stop actually took.
                    crate::cli::CliResponse::ok_json(format!(
                        r#"{{"ok":true,"running":{}}}"#,
                        if st.running { "true" } else { "false" }
                    ))
                }
                Err(e) => crate::cli::CliResponse::bad_request(e),
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/tunnel/disable — PRD tunnel-disable-unpair §2A: the
        // persisted PAUSE. Writes `enabled: false` into ~/.k2/tunnel.json
        // (so restarts/reboots/orphaned daemons all respect it — the
        // spawn gate re-reads the flag from disk at every frpc spawn) and
        // stops the live connector. Identity/lease intact; /enable is the
        // symmetric undo.
        //
        // Method gate: explicit `require_post` (feedback_post_only_route_
        // guards). OWNER-ONLY: same tier as start/stop — pausing the
        // host's exposure is tunnel control.
        "/cli/tunnel/disable" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::rt::spawn_blocking(k2_core::tunnel::disable_tunnel)
                .await
                .unwrap_or_else(|e| Err(format!("worker join: {e}")));
            let resp = match result {
                Ok(status) => {
                    // Connector is down; push the cleared status (#675.5).
                    let _ = crate::session_events::emit(
                        crate::session_events::SessionEvent::TunnelStatusChanged {
                            running: false,
                            public_url: None,
                        },
                    );
                    crate::cli::CliResponse::ok_json(
                        serde_json::to_string(&status)
                            .unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}")),
                    )
                }
                Err(e) => crate::cli::CliResponse::bad_request(e),
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/tunnel/enable — PRD tunnel-disable-unpair §2A: the
        // one-click undo of /disable. Persists `enabled: true` (plus an
        // optional `subdomain` override, mirroring /start) and brings the
        // tunnel up when the config is connectable.
        //
        // Method gate + OWNER-ONLY: identical tier to /start (enabling IS
        // starting, with the flag write in front).
        "/cli/tunnel/enable" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let subdomain = params
                .get("subdomain")
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty());
            // 0.45.2: optional `auto_start=1|0` persists the re-launch-on-
            // boot flag (the CLI sends 1 unless --no-auto-start; the app's
            // Start sends nothing — its toggle owns the flag). An
            // unrecognized value is a 400, never a silent default.
            let auto_start = match params.get("auto_start").map(|s| s.trim().to_ascii_lowercase()) {
                None => None,
                Some(v) if v.is_empty() => None,
                Some(v) if matches!(v.as_str(), "1" | "true" | "on" | "yes") => Some(true),
                Some(v) if matches!(v.as_str(), "0" | "false" | "off" | "no") => Some(false),
                Some(v) => {
                    let resp = crate::cli::CliResponse::bad_request(format!(
                        "auto_start must be 1 or 0, got {v:?}"
                    ));
                    super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                        .await;
                    return DispatchOutcome::Done;
                }
            };
            let daemon_port = state.port;
            let result = crate::rt::spawn_blocking(move || {
                k2_core::tunnel::enable_tunnel(subdomain, daemon_port, auto_start)
            })
            .await
            .unwrap_or_else(|e| Err(format!("worker join: {e}")));
            let resp = match result {
                Ok(status) => {
                    let _ = crate::session_events::emit(
                        crate::session_events::SessionEvent::TunnelStatusChanged {
                            running: status.running,
                            public_url: status.public_url.clone(),
                        },
                    );
                    let mut v = serde_json::to_value(&status)
                        .unwrap_or_else(|_| serde_json::json!({}));
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert(
                            "autoStart".to_string(),
                            serde_json::Value::Bool(
                                k2_core::tunnel::config::load().map(|c| c.auto_start).unwrap_or(false),
                            ),
                        );
                    }
                    crate::cli::CliResponse::ok_json(v.to_string())
                }
                Err(e) => crate::cli::CliResponse::bad_request(e),
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // POST /cli/tunnel/release — PRD tunnel-disable-unpair §2B: the
        // DESTRUCTIVE unpair. Stops the tunnel, reports the release
        // upstream (queued + replayed at boot when offline), tombstones
        // `~/.k2/unpaired.json`, and DELETES this device's tunnel identity
        // (tunnel.json + rendered frpc.toml + E2E keypair). The device can
        // never re-claim the subdomain; re-pairing mints a fresh identity.
        //
        // Requires `confirm=1` (or `true`/`yes`) — a destructive verb must
        // never fire from a bare POST; the CLI's `--confirm` and the app's
        // confirm dialog both map here. Method gate + OWNER-ONLY: the most
        // privileged tunnel op there is.
        "/cli/tunnel/release" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let confirmed = matches!(
                params.get("confirm").map(|s| s.as_str()),
                Some("1") | Some("true") | Some("yes")
            );
            let resp = if !confirmed {
                crate::cli::CliResponse::bad_request(
                    concat!(
                        "release is destructive and permanent for this device — \
                     pass confirm=1 (CLI: `",
                        cli_name!(),
                        " tunnel release --confirm`)"
                    )
                    .to_string(),
                )
            } else {
                // 0.45.2: `mode=forget` forgets locally (nothing upstream);
                // a plain release reports upstream only when this device's
                // tunnel is connected (the holder). Either way the daemon
                // moves off the name (listener, cert renewer, routes).
                crate::tunnel_identity_routes::handle_release(
                    crate::tunnel_identity_routes::release_mode(&params),
                    state.port,
                )
                .await
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // 0.46.4 first run without git (`git_tools_routes`). GET the state
        // (any login or agent passport: it only reads); POST install is
        // OWNER-ONLY (it opens Apple's installer dialog on this machine);
        // POST recheck looks for git again and does the waiting git steps
        // (any login or agent passport). Probes and git run on a blocking
        // thread.
        p @ ("/cli/git-tools" | "/cli/git-tools/install" | "/cli/git-tools/recheck") => {
            let p = p.to_string();
            if p != "/cli/git-tools" && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if p == "/cli/git-tools/install" {
                // 0.46.5 (first-run review item 13): an agent's passport
                // gets a teaching owner_only (exit 3 in the CLI), not the
                // bare "invalid or missing token".
                if !super::http::token_is_owner(&query, state.token.as_str())
                    && crate::session_token::validate_hook(presented_bearer(&query, bearer_token.as_deref())).is_some()
                {
                    let _ = stream.read(&mut buf).await;
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        &crate::git_tools_routes::agent_install_refusal(),
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
                if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                    return DispatchOutcome::Done;
                }
            } else if !token_or_scoped_hook_auth(&p, &query, bearer_token.as_deref(), state.token.as_str()).0 {
                // Status and recheck: any login, or an agent's passport
                // (0.46.5, first-run review item 13: agents got 403). They
                // read, or run only git steps that already wait.
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            if is_post {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            } else {
                // Consume the peeked GET head: left unread, the keep-alive
                // loop answered it again, and the next request on this
                // socket (Settings' update check) got this git-tools body.
                let _ = stream.read(&mut buf).await;
            }
            // `format=text`: plain lines for `k2 git-tools` (no python3).
            let as_text = query.split('&').any(|kv| kv == "format=text");
            let resp = crate::rt::spawn_blocking(move || match p.as_str() {
                "/cli/git-tools/install" => crate::git_tools_routes::handle_install(is_post, as_text),
                "/cli/git-tools/recheck" => crate::git_tools_routes::handle_recheck(is_post, as_text),
                _ if is_post => crate::cli_response::CliResponse::method_not_allowed(),
                _ => crate::git_tools_routes::handle_status(as_text),
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // The handover to K5 (brand k2): the owner token, then the person at this computer.
        #[cfg(k2_bridge_serve)]
        p if crate::k5_handover::arm::is_route(p) => crate::k5_handover::arm::serve_http(&mut *stream, &mut buf, &query, state.token.as_str(), is_post, p).await,
        // POST /cli/tunnel/switch — 0.45.2: move this device to another
        // subdomain in one step (Settings picker, `k2 tunnel switch`). JSON
        // body `{subdomain, token?, deviceId?, deviceLabel?, start?}`. Binds
        // the new name, then moves the E2E listener, cert renewer, nested
        // routes and frpc; a failed step rolls back to the old name. 200
        // with the step report (`ok`, `rolledBack`, `steps[]`).
        // Multi-zone A3: the zone-cert CSR and import share this owner gate.
        // Method gate + OWNER-ONLY: same tier as start/release (it changes
        // what this machine exposes publicly).
        p @ ("/cli/tunnel/switch" | "/cli/tunnel/zone-cert/csr" | "/cli/tunnel/zone-cert/import") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            if crate::tunnel_identity_routes::serve_owner_post(p, &mut *stream, &mut buf, state.port, ingress.as_str()).await {
                return DispatchOutcome::Done;
            }
        }
        // POST /cli/tunnel/subdomains/claim | /unclaim — 0074 nested-
        // subdomain workspace attribution. Attribute (or drop) a nested
        // label's `label → project_id` row; the CLI's create/point/rm
        // seams and the explicit claim/unclaim verbs both land here.
        //
        // Method gate: explicit `require_post` (the top-level dispatch
        // lets a GET through on POST-allowlisted routes; the GET chain
        // additionally 405s these paths — feedback_post_only_route_guards).
        //
        // Auth: `token_ok` (owner OR connect-user session), the same tier
        // as every other /cli data write (set-tab-title precedent). This
        // writes workspace METADATA, not tunnel control — no exposure
        // change, so no require_owner. No body — label + project ride the
        // query string (short, non-secret). DB work on a blocking thread.
        p @ ("/cli/tunnel/subdomains/claim" | "/cli/tunnel/subdomains/unclaim") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Params come from the query string AND the form-encoded POST
            // body (the CLI's cli_post_form transport), body winning on
            // key collision — the inbox-routes convention.
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            let unclaim = p.ends_with("/unclaim");
            let label_caller = label_caller_for(false, &query, state.token.as_str());
            // A Member login names no workspace here: which workspace holds
            // an address is an Owner or Admin decision (agents use their own
            // `/cli/publish/subdomain/*` routes, which stamp their workspace).
            if let Some(refused) = crate::misc_routes::member_workspace_target_refusal(&label_caller, &params) {
                super::http::send_response(&mut *stream, refused.status, refused.content_type, &refused.body).await;
                return DispatchOutcome::Done;
            }
            let result = crate::rt::spawn_blocking(move || {
                crate::label_owner::with_caller(label_caller, || {
                    if unclaim {
                        crate::misc_routes::handle_subdomain_unclaim(&params)
                    } else {
                        crate::misc_routes::handle_subdomain_claim(&params)
                    }
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli::CliResponse::bad_request(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // POST /cli/tunnel/subdomains/refresh — publish-mutation realtime
        // nudge: re-pull the subdomain map from the control plane NOW (the
        // same fetch as the connector's periodic poll) so a just-created/
        // repointed/removed URL shows up in the UIs without waiting for the
        // next poll tick. The CLI calls this best-effort right after every
        // successful control-plane create/point/rm. The landed map goes
        // through `store()` → change-detect → `tunnel_subdomains_changed`
        // broadcast automatically; the handler emits nothing itself.
        //
        // Method gate: explicit `require_post` (feedback_post_only_route_
        // guards; the GET chain additionally 405s this path). Auth:
        // `token_ok` — same tier as claim/unclaim; this only refreshes a
        // cache the daemon already maintains on a timer, not tunnel control.
        // No params. Blocking control-plane HTTP on a worker thread.
        "/cli/tunnel/subdomains/refresh" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result =
                crate::rt::spawn_blocking(crate::misc_routes::handle_subdomain_refresh)
                    .await
                    .unwrap_or_else(|e| {
                        crate::cli::CliResponse::bad_request(format!("worker join: {e}"))
                    });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // POST /cli/connect/proxy — the `k2` CLI's control-plane calls
        // (`k2 publish status`, `subdomain list|create|point|rm`) made by
        // the daemon with the tunnel token it holds (vault-aware since
        // 0.45.4; the token never reaches the CLI). Allowlisted method +
        // endpoint only (`k2_core::tunnel::cp_proxy`).
        //
        // Auth: the owner token or an Owner/Admin login (whole allowlist),
        // OR an agent passport (an agent verb, like `/cli/publish/run`):
        // `connect_proxy` lets an agent list and manage only its OWN
        // workspace's nested labels. Member logins and app passes are
        // refused. Mutating, so POST only. The audit line names the
        // caller, method and endpoint — never the token or the body.
        "/cli/connect/proxy" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let principal = if super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                None
            } else {
                match scoped_hook_auth(&path, &query, bearer_token.as_deref()) {
                    (true, Some(p)) => Some(p),
                    _ => {
                        let _ = stream.read(&mut buf).await;
                        super::http::send_response(
                            &mut *stream,
                            "403 Forbidden",
                            "application/json",
                            r#"{"error":"invalid or missing token"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            };
            let body_bytes = match super::http::read_post_body_capped(
                &mut *stream,
                &mut buf,
                k2_core::tunnel::cp_proxy::MAX_BODY_BYTES * 2,
            )
            .await
            {
                Ok(b) => b,
                Err(refused) => {
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        r#"{"error":"connect proxy body too large","code":"bad_request"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let caller = super::http::actor_label(&query, state.token.as_str(), bearer_token.as_deref())
                .unwrap_or_else(|| "unknown".to_string());
            let result = crate::rt::spawn_blocking(move || {
                let r = crate::connect_proxy::handle(&body_bytes, principal.as_ref());
                let what = serde_json::from_slice::<serde_json::Value>(&body_bytes)
                    .ok()
                    .map(|v| {
                        // Debug-quoted: client text never forges a log line.
                        let field = |k: &str| {
                            let s = v.get(k).and_then(|m| m.as_str()).unwrap_or("?");
                            format!("{:?}", s.chars().take(120).collect::<String>())
                        };
                        format!("{} {}", field("method"), field("endpoint"))
                    })
                    .unwrap_or_else(|| "?".to_string());
                k2_core::log_debug!("[connect/proxy] {what} caller={caller} -> {}", r.status);
                r
            })
            .await
            .unwrap_or_else(|e| crate::cli::CliResponse::bad_request(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // POST /cli/daemon/restart — K2SO #651, supervisor-agnostic remote
        // daemon restart (the foundational slice: bounce a remote K2 server
        // with no GUI).
        //
        // Restart MECHANISM is deliberately NOT `launchctl` (macOS-only).
        // The daemon will also run headless under systemd `Restart=always`.
        // Both supervisors respawn a process that exits, so we restart by
        // TRIGGERING GRACEFUL SHUTDOWN: fire the same `shutdown_tx` the
        // SIGINT handler uses → async_main wakes, tears down (the new reaper
        // reaps PTY children — an abrupt `std::process::exit` would ORPHAN
        // them), the process exits, launchd/systemd respawns it.
        //
        // Method gate: explicit `require_post` — the top-level dispatch lets
        // a GET through on POST-allowlisted routes, and a curl GET must
        // never bounce the daemon (feedback_post_only_route_guards).
        //
        // Auth: `require_owner_or_admin` (K2SO #660). The OWNER token still
        // authorizes (the on-box host owner). ADDITIONALLY a connect-user
        // SESSION whose role is Owner or Admin authorizes — that is the ONLY
        // way a remote user restarting the host OVER K2 Connect can be
        // authorized, since the remote user never holds the on-box owner
        // token. A Member session (or an unknown/missing token) is rejected
        // with 403. Exactly one 403 is written on rejection (the guard owns
        // the response path).
        "/cli/daemon/restart" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            // No JSON body — token rides the query string. Drain to flush.
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;

            // Write + FLUSH the 200 BEFORE anything can trigger shutdown, so
            // the caller always sees the ack even on the fastest teardown.
            super::http::send_response(
                &mut *stream,
                "200 OK",
                "application/json",
                r#"{"ok":true,"restarting":true}"#,
            )
            .await;
            let _ = stream.flush().await;

            // SEAM (#651): `shutdown_tx` is `Some` only in the running
            // daemon. In the test harness it is `None`, so the happy-path
            // (200 + would-restart) is asserted WITHOUT ever firing a real
            // restart — a test must NEVER kill the test process.
            if let Some(tx) = state.shutdown_tx.clone() {
                // k2-ptyd P57: `?end_agents=1` restarts WITHOUT keeping the
                // agent sessions (§7.6 EndAgents); a plain restart keeps
                // ptyd-hosted agents running for the next daemon (L3).
                if query.split('&').any(|kv| kv == "end_agents=1" || kv == "end_agents=true") {
                    crate::daemon_stop::request_end_agents();
                }
                // Detached task: sleep briefly so the flushed 200 lands and
                // the socket drains on the client side, THEN trigger the
                // graceful teardown. We do NOT block this connection on it.
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    k2_core::log_debug!(
                        "[daemon] #651 restart requested — triggering graceful shutdown"
                    );
                    let _ = tx.send(());
                });
            }
            return DispatchOutcome::Done;
        }
        // k2-ptyd S3 (prd-k2-ptyd-v1 P52, L2) — POST /cli/daemon/stop: QUIT
        // the daemon. Unlike /cli/daemon/restart this ends every agent
        // session (§7.6 EndAgents) and keeps the supervisor from respawning
        // the daemon (launchd `unload -w` from a detached helper; systemd
        // `stop --no-block`; no supervisor: plain shutdown). Same gate as
        // restart: POST only, owner or a Connect Owner/Admin.
        "/cli/daemon/stop" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            super::http::send_response(&mut *stream, "200 OK", "application/json", r#"{"ok":true,"stopping":true}"#)
                .await;
            let _ = stream.flush().await;
            // SEAM (as #651): the harness has no shutdown_tx and must never
            // stop the test process.
            if let Some(tx) = state.shutdown_tx.clone() {
                crate::daemon_stop::request_quit(); // a quit: on a Mac the menu-bar icon goes too
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    k2_core::log_debug!("[daemon] stop requested — ending agents and stopping");
                    crate::daemon_stop::stop_via_supervisor(tx);
                });
            }
            return DispatchOutcome::Done;
        }
        // Runtime stage H — POST /cli/daemon/handoff: a no-downtime restart.
        // A fresh copy of the binary at the boot path takes the listening
        // sockets over; this daemon drains its live App splices and exits
        // (handoff/mod.rs). Same gate as /cli/daemon/restart. 409 with the
        // reason when this daemon can't hand off (launchd, no drop-in); the
        // caller can fall back to /cli/daemon/restart.
        "/cli/daemon/handoff" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            // SEAM (as #651): the harness has no shutdown_tx and must never
            // hand off the test process.
            let Some(tx) = state.shutdown_tx.clone() else {
                let body = serde_json::json!({"ok": true, "handoff": "would-start", "note": "test-seam: no shutdown_tx"});
                super::http::send_response(&mut *stream, "200 OK", "application/json", &body.to_string()).await;
                return DispatchOutcome::Done;
            };
            let exe = crate::handoff::boot_exe();
            let res = match exe {
                Some(exe) => crate::handoff::start(exe, Some(tx)),
                None => Err("the daemon's executable path is unknown".to_string()),
            };
            match res {
                Ok(()) => {
                    let body = serde_json::json!({"ok": true, "handoff": "started"});
                    super::http::send_response(&mut *stream, "202 Accepted", "application/json", &body.to_string()).await;
                }
                Err(e) => {
                    let body = serde_json::json!({"ok": false, "error": "handoff_unavailable", "message": e});
                    super::http::send_response(&mut *stream, "409 Conflict", "application/json", &body.to_string()).await;
                }
            }
            let _ = stream.flush().await;
            return DispatchOutcome::Done;
        }
        // POST /cli/daemon/handoff/setup — install (or re-assert) the unit's
        // hand-off drop-in now (boot does it too). System units go through
        // the root helper (protocol 5); user units are written directly.
        "/cli/daemon/handoff/setup" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(crate::handoff_setup::install)
                .await
                .unwrap_or_else(|e| Err(format!("worker join: {e}")));
            let (status, body) = match r {
                Ok(changed) => (
                    "200 OK",
                    serde_json::json!({"ok": true, "changed": changed, "dropin": crate::handoff_setup::dropin_state()}),
                ),
                Err(e) => ("409 Conflict", serde_json::json!({"ok": false, "error": "dropin_unavailable", "message": e})),
            };
            super::http::send_response(&mut *stream, status, "application/json", &body.to_string()).await;
        }
        // GET /cli/daemon/handoff/status — can this daemon hand off, and is
        // the unit drop-in in place.
        "/cli/daemon/handoff/status" => {
            // A refusal drains the request itself; on success drain it here
            // (keep-alive: an unconsumed request is answered again forever).
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query).await;
            let body = crate::rt::spawn_blocking(crate::handoff_setup::status_json)
                .await
                .unwrap_or_else(|e| serde_json::json!({"error": format!("worker join: {e}")}));
            super::http::send_response(&mut *stream, "200 OK", "application/json", &body.to_string()).await;
        }
        // 0.47.1 agent sudo (`/cli/sudo/*`) and the server login
        // (`/cli/server-login/*`). Floors in route_policy; the handlers
        // classify the caller (an agent's fence decides at each request;
        // the login changes are the owner's). POST-only routes answer 405.
        p if crate::agent_sudo::is_route(p) || crate::server_login_routes::is_route(p) => {
            let sudo = crate::agent_sudo::is_route(p);
            let post_only = if sudo { crate::agent_sudo::is_post_route(p) } else { crate::server_login_routes::is_post_route(p) };
            if post_only && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let cap = if sudo { crate::agent_sudo::MAX_BODY } else { crate::server_login_routes::MAX_BODY };
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, cap).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = if sudo { crate::agent_sudo::too_large() } else { crate::server_login_routes::too_large() };
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                if sudo {
                    crate::agent_sudo::handle(&p_owned, &who, is_post, &body_bytes, &params, "tcp")
                } else {
                    crate::server_login_routes::handle(&p_owned, &who, is_post, &body_bytes, &params, "tcp")
                }
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.46.6 — the public-ports view and the owner's firewall options
        // (`/cli/firewall/*`), and front443's owner passthrough names
        // (`/cli/front/passthrough*`). Floors in route_policy; the handler
        // classifies the caller (reads: people and passports; changes:
        // people only, an agent is `owner_only`).
        p if crate::firewall::routes::is_route(p) => {
            if crate::firewall::routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::firewall::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::firewall::routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let port = state.port;
            let r = crate::rt::spawn_blocking(move || crate::firewall::routes::handle(&p_owned, &who, is_post, &body_bytes, &params, port))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Remote desktop (prd-remote-desktop-tab-v1 §5, 0.46.11):
        // `/cli/desktop/*`. Floors in route_policy; the handler classifies
        // the caller (people only: an agent passport, App pass or API key
        // is `desktop_people_only`), and every write is POST-only here and
        // in the handler.
        p if crate::desktop::routes::is_route(p) => {
            if crate::desktop::routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::desktop::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::desktop::routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let token = super::http::extract_token(&query)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .or_else(|| bearer_token.clone())
                .unwrap_or_default();
            let params = super::http::parse_params(&path, &query);
            let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
            let ingress_label = ingress.for_desktop(peer_ip(stream)).as_str().to_string();
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                let req = crate::desktop::routes::Req {
                    path: &p_owned,
                    is_post,
                    body: &body_bytes,
                    params: &params,
                    ingress: &ingress_label,
                    ip: &ip,
                    token: &token,
                };
                crate::desktop::routes::handle(&who, &req)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // front443 — GET /cli/front/status: the box :443 SNI router (socket,
        // routes, cap, per-outcome counters).
        // Who (0.46.6): the firewall's people (the owner, an Admin login, a
        // shell tab); an agent is `403 owner_only` (`front_caller`).
        "/cli/front/status" => {
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            if let Err(r) = crate::firewall::routes::front_caller(&who, &path) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query).await;
            let body = crate::rt::spawn_blocking(crate::front443::status_json)
                .await
                .unwrap_or_else(|e| serde_json::json!({"error": format!("worker join: {e}")}));
            super::http::send_response(&mut *stream, "200 OK", "application/json", &body.to_string()).await;
        }
        // POST /cli/front/enable `{"mail": bool}` — install the root
        // helper's :443 socket for this daemon (protocol 8), move Skin
        // Direct's Caddy (and, opt-in, Stalwart) behind it, then restart
        // once to take the socket (same restart path as /cli/daemon/restart).
        // POST /cli/front/disable — the reverse; no restart.
        "/cli/front/enable" | "/cli/front/disable" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let actor = match crate::firewall::routes::front_caller(&who, &path) {
                Ok(a) => a,
                Err(r) => {
                    let _ = stream.read(&mut buf).await;
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            };
            let raw = super::http::read_post_body(&mut *stream, &mut buf).await;
            let enable = path == "/cli/front/enable";
            let mail = serde_json::from_slice::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.get("mail").and_then(serde_json::Value::as_bool))
                .unwrap_or(false);
            let port = state.port;
            let r = crate::rt::spawn_blocking(move || {
                let r = if enable { crate::front443::enable(mail, port) } else { crate::front443::disable(port) };
                if r.is_ok() {
                    let act = if enable { "enable" } else { "disable" };
                    crate::firewall::routes::audit_front(act, &actor, if enable && mail { "mail" } else { "" });
                }
                r
            })
            .await
            .unwrap_or_else(|e| Err((500, "worker_join", e.to_string())));
            // A restart to take the socket is systemd's, scheduled by the
            // root helper (`front install`), never this process exiting.
            let (status, body) = match r {
                Ok(v) => ("200 OK", v),
                Err((code, err, msg)) => {
                    let status = match code {
                        400 => "400 Bad Request",
                        409 => "409 Conflict",
                        _ => "500 Internal Server Error",
                    };
                    (status, serde_json::json!({"ok": false, "error": err, "message": msg}))
                }
            };
            super::http::send_response(&mut *stream, status, "application/json", &body.to_string()).await;
            let _ = stream.flush().await;
            return DispatchOutcome::Done;
        }
        // #58 Phase-1 close — POST /cli/daemon/hook-revoke-all. The global
        // scoped-hook-token KILL SWITCH: bump the daemon-wide hook epoch so
        // every already-minted scoped token (stamped with the old epoch) goes
        // stale at once (instant + restart-surviving). OWNER-ONLY — this is a
        // documented panic switch, NOT owner-or-admin: a connect-user (even an
        // Admin) must not be able to mass-revoke the box's agent credentials.
        // Method-gated (require_post) so a stray GET can't trip it
        // (feedback_post_only_route_guards). Additive: this is the ONLY new
        // arm in the core dispatcher for #58 — the verb channel touches this
        // file zero times.
        "/cli/daemon/hook-revoke-all" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            crate::session_token::revoke_all();
            super::http::send_response(
                &mut *stream,
                "200 OK",
                "application/json",
                r#"{"ok":true,"revoked":"all-scoped-hook-tokens"}"#,
            )
            .await;
            return DispatchOutcome::Done;
        }
        // ── K2SO P3 — remote daemon self-UPDATE (binary-swap shape) ─────────
        //
        // All three POST routes are OWNER/ADMIN-gated (require_owner_or_admin,
        // K2SO #660) — the same tier as restart: a remote Owner/Admin over K2
        // Connect can drive an update with their SESSION token (they never
        // hold the on-box owner token), but a Member is barred. Each route is
        // explicitly POST-gated (require_post) per feedback_post_only_route_
        // guards: the top-level dispatch lets a GET through on POST-allowlisted
        // routes, and a curl GET must never download/swap/restart the daemon.
        //
        // Network I/O (manifest fetch, artifact download) runs on the blocking
        // pool so it NEVER ties up an accept-loop thread.
        //
        // POST /cli/daemon/update/check — fetch daemon-latest.json, compare to
        // the running version, report {current,latest,available,notes?,url?}.
        // Read-only (only the small JSON manifest is fetched).
        "/cli/daemon/update/check" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // Blocking HTTP fetch off the accept loop. 0.46.3: cached
            // (10 min); `{"fresh":true}` skips the cache.
            let r = crate::rt::spawn_blocking(move || {
                crate::update_routes::handle_check_body(&body_bytes)
            })
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/daemon/update/start {version?} — create an async job that
        // downloads this platform's artifact + .sig, VERIFIES minisign against
        // the embedded pubkey (MANDATORY — abort on mismatch), verifies sha256,
        // and stages it. Returns {job_id} immediately; the download runs on a
        // detached worker so the HTTP thread is never blocked.
        "/cli/daemon/update/start" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // handle_start does a (blocking) manifest fetch up front (Shape B)
            // then spawns the detached download worker; run the up-front part
            // off the accept loop too. For a "bundled-app" host it instead
            // emits the app:update-trigger frame over `event_tx` (Shape A) and
            // returns immediately. Thread the broadcast sender in for that.
            let event_tx = Some(state.event_tx.clone());
            let (caller_is_owner, started_by) = crate::update_verifications::start_caller(&query, state.token.as_str());
            let r = crate::rt::spawn_blocking(move || {
                crate::update_routes::handle_start(&body_bytes, event_tx, caller_is_owner, started_by)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/daemon/app-update/progress {job_id,phase,progress?,error?}
        // — Shape A phase-relay (0.39.35). The co-located Tauri app POSTs here
        // at each step of its OWN updater so `/cli/daemon/update/status`
        // reflects app-side progress uniformly. Same owner/admin gate +
        // explicit POST gate as the other update routes. Bad phase ⇒ 400.
        "/cli/daemon/app-update/progress" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::update_routes::handle_app_update_progress(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/daemon/update/apply {job_id} — only when phase==staged.
        // Backs up the running binary, spawns a DETACHED swap/rollback helper,
        // then triggers the P0 graceful shutdown so the supervisor respawns the
        // NEW binary. SEAM: `shutdown_tx` is `None` in the test harness, so the
        // handler returns its 200 ack and SKIPS the backup/helper/shutdown — a
        // test NEVER swaps the binary or kills the process. Real swap/restart is
        // e2e-smoke-test-pending.
        "/cli/daemon/update/apply" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let shutdown_tx = state.shutdown_tx.clone();
            let r = crate::update_routes::handle_apply(&body_bytes, shutdown_tx);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /cli/daemon/update/latest — 0.46.3: the cheap "is there an
        // update?" signal for every login (Member and up) and the owner
        // token: {current, installKind, latestKnown|null}. Never fetches —
        // it reads what `check` or the daily refresh last saw. `channel`: betaUpdates.
        "/cli/daemon/update/latest" | "/cli/daemon/update/channel" => {
            let _ = stream.read(&mut buf).await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let r = if path == "/cli/daemon/update/channel" { crate::update_routes::handle_channel() } else { crate::update_routes::handle_latest_known() };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /cli/daemon/update/status?job_id= — poll a job's phase/progress.
        // Read-only, but gated to the SAME owner/admin tier as the mutating
        // update routes (a Member who can't start/apply an update has no need
        // to watch one). Dispatched here (not via the /cli/ catchall, which
        // would accept any session) so the gate is explicit.
        "/cli/daemon/update/status" => {
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let _ = stream.read(&mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let job_id = params.get("job_id").cloned().unwrap_or_default();
            let r = crate::update_routes::handle_status(&job_id);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET/POST /cli/tunnel/config — read or set the K2 Connect tunnel
        // config. GET returns a REDACTED view (tokenSet bool, never the
        // secret token); POST applies a partial update and persists
        // ~/.k2/tunnel.json. This is what the desktop K2 Connect page
        // calls to BIND a chosen subdomain (token + subdomain) before
        // `start`. GET must NOT read a body (read_post_body blocks on a
        // bodyless keep-alive GET); only POST drains the body.
        "/cli/tunnel/config" => {
            // Auth split (K2SO #617, POST relaxed for K2 Cloud re-pair):
            // POST MUTATES the host's tunnel binding (token + subdomain)
            // → OWNERSHIP-TIER: the on-box owner token OR an Owner-ROLE
            // connect session (`owner_role_identity`, the 8ca53aa bar —
            // NOT Admin: tunnel identity is ownership-level). Hosted (K2
            // Cloud) customers re-pair a subdomain through the `k2cloud`
            // Owner-role session and never hold the daemon token; the
            // subsequent re-dial goes through /cli/daemon/restart, so
            // start/stop stay strictly owner-token-only (a remote session
            // severing its own tunnel is a footgun). GET returns a
            // redacted, read-only view → authorized (`token_ok`; a
            // connect-user may read it). A must-change-password session
            // never reaches here (session_password_gate chokepoint).
            // Config changes log the NON-secret acting identity — never
            // the token value.
            let post_actor: Option<String> = if is_post {
                let Some(actor) =
                    super::http::owner_role_identity(&query, state.token.as_str())
                else {
                    let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        r#"{"error":"invalid or missing token"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                };
                Some(actor)
            } else {
                if !super::http::token_ok(&query, state.token.as_str()) {
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        r#"{"error":"invalid or missing token"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
                None
            };
            let resp = if is_post {
                let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
                match serde_json::from_slice::<k2_core::tunnel::TunnelConfigUpdate>(&body_bytes) {
                    Ok(upd) => {
                        // Non-secret change summary for the audit line
                        // (subdomain is public; the token NEVER logs —
                        // only whether one was supplied).
                        let sub = upd.subdomain.clone();
                        let token_updated =
                            upd.token.as_deref().is_some_and(|t| !t.trim().is_empty());
                        // 0.45.2: a write that changes the subdomain, token
                        // or E2E flag moves the daemon to the new identity
                        // (listener, cert renewer, routes; a running tunnel
                        // restarts under it) — no daemon restart needed.
                        let resp =
                            crate::tunnel_identity_routes::handle_config_post(upd, state.port)
                                .await;
                        if resp.status == "200 OK" {
                            let actor = post_actor.as_deref().unwrap_or("owner-token");
                            k2_core::log_debug!(
                                "[tunnel] config updated by {actor} (subdomain={}, tokenUpdated={token_updated})",
                                sub.as_deref().unwrap_or("<unchanged>"),
                            );
                        }
                        resp
                    }
                    Err(e) => {
                        crate::cli::CliResponse::bad_request(format!("invalid JSON body: {e}"))
                    }
                }
            } else {
                // Consume the peeked GET head. Without this the keep-alive
                // loop answered the same GET again and again on one socket
                // (a client that read late got several bodies glued
                // together: tunnel_disable_unpair_integration, ~1 in 3
                // runs under CPU load). The keep-alive ratchet missed it
                // because the POST branch above does consume.
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                match k2_core::tunnel::get_config_view() {
                    Ok(view) => crate::cli::CliResponse::ok_json(
                        serde_json::to_string(&view)
                            .unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}")),
                    ),
                    Err(e) => crate::cli::CliResponse::bad_request(e),
                }
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // GET /cli/tunnel/account-db — 0.46.19 (connect-db-guard-v1): the
        // K2 Connect account server this daemon uses (`url`), where it
        // came from (`source` env | setting | served | default, `kind`
        // override | served | default), whether it is checked before a
        // token goes to it, and the base the relay list served. `?check=1`
        // runs the check now (blocking, so off the async workers) and adds
        // `check: {ok, needed, error}`: the desktop asks it before a
        // password grant, `k2 connect login` reads the base. Read-only, so
        // any login reads it (`token_ok`, as GET /cli/tunnel/config); a
        // POST is a 405.
        "/cli/tunnel/account-db" => {
            if is_post {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let r = crate::cli::CliResponse::method_not_allowed();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Consume the GET head (see the config arm above).
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let run_check = params.get("check").is_some_and(|v| v == "1" || v == "true");
            let resp = match crate::rt::spawn_blocking(move || k2_core::connect_db::view(run_check)).await {
                Ok(v) => crate::cli::CliResponse::ok_json(v.to_string()),
                Err(e) => crate::cli::CliResponse::bad_request(format!("account server view failed: {e}")),
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // ── K2SO #617 + #629 — connect-user management ──────────────────
        //
        // These `/cli/users/*` routes manage the public-tunnel auth
        // boundary. Pre-#629 they were strict OWNER-ONLY (require_owner).
        // K2SO #629 introduces a 3-role model (Owner>Admin>Member): the
        // management routes now accept the owner token OR a session whose
        // user `can_manage_users` (Admin|Owner) via `require_manage`, which
        // returns the actor's resolved Role. For remove/set-disabled we
        // additionally enforce `can_act_on` INSIDE the handler so an Admin
        // can't act on an Owner-role target (handler 403s). set-password +
        // policy stay OWNER-ONLY for now (require_owner). set-role is
        // Owner-only (can_change_roles). POST-gated per
        // feedback_post_only_route_guards.
        p if crate::login_reset_routes::is_route(p) => if crate::login_reset_routes::serve_tcp(&{ let (pip, rip, hb) = (peer_ip(stream), relay_client_ip(ingress, stream), &headers_blob); move || door_admit(crate::login_throttle::Door::LoginLink, &state.login_limiter, ingress, pip, hb, &trusted_proxies_from_env(), rip, None) }, &|| state.login_limiter.record_global_failure(crate::login_throttle::Door::LoginLink, state.login_limiter.now()), &mut *stream, &mut buf, is_post, p, &query, bearer_token.as_deref(), state.token.as_str(), ingress.as_str()).await { return DispatchOutcome::Done; },
        "/cli/users/add" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // Owner OR a managing (Admin|Owner) session. Member/unknown → 403.
            let Some(actor_role) = super::http::require_manage(&mut *stream, &mut buf, &query, state.token.as_str()).await else {
                return DispatchOutcome::Done;
            };
            // 0.46.20: the owner token's owner add takes this computer's check.
            let by_owner_token = super::http::token_is_owner(&query, state.token.as_str());
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.8: who made the login, for the auth-audit line (the
            // gate above already proved one of these two).
            let actor_for_audit = if by_owner_token {
                "owner-token".to_string()
            } else {
                super::http::extract_token(&query)
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|u| format!("user:{u}"))
                    .unwrap_or_else(|| "-".to_string())
            };
            let target_for_audit = crate::connect_users_routes::login_body_username(&body_bytes);
            // argon2 hashing (and an owner's user check): off the accept loop.
            let r = crate::rt::spawn_blocking(move || {
                crate::connect_users_routes::handle_add_as(actor_role, by_owner_token, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            let client = if web_client_header { "web" } else { "api" };
            crate::connect_users_routes::audit_add(&r, &target_for_audit, &actor_for_audit, ingress.as_str(), client);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/users/remove" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // OWNER-ONLY (#629): removing users is reserved for owners. Admins
            // can add + enable/disable, but never remove. Same gate as
            // set-role (`can_change_roles` == actor is Owner / owner token).
            let actor_role = super::http::actor_role(&query, state.token.as_str());
            if !actor_role.map(k2_core::connect_users::can_change_roles).unwrap_or(false) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // Gate above guarantees the actor is Owner; pass it through (handle_remove's can_act_on is a no-op for an Owner actor).
            let r = crate::connect_users_routes::handle_remove(
                actor_role.unwrap_or(k2_core::connect_users::Role::Owner),
                &body_bytes,
            );
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/users/set-password" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // OWNERSHIP tier (#629 + Linux/cloud reality): on-box owner
            // token OR Owner-ROLE connect session (`can_change_roles`).
            // Pre-fix this used `require_owner` (daemon token only). On
            // Linux hosted boxes the desktop is almost always connected
            // with a connect-user Owner session (seed-users / first owner),
            // never the raw daemon token — so Settings → reset password
            // always 403'd with "invalid or missing token" while local
            // macOS (real owner token) worked. Match set-role's gate.
            // Admin still barred (password reset stays Owner-level).
            //
            // PRD connect-login-edge-only R1: the actor is resolved HERE
            // (owner token vs Owner-role session + its username) so the
            // handler can apply `can_act_on`, keep a reset of the caller's
            // own login (0.46.18: never temporary), default someone else's
            // to temporary, and revoke the target's sessions.
            let actor = super::http::set_password_actor(&query, state.token.as_str());
            let Some(actor) = actor else {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let target_for_audit =
                crate::connect_users_routes::login_body_username(&body_bytes);
            let actor_for_audit = match &actor {
                crate::connect_users_routes::SetPasswordActor::OwnerToken => {
                    "owner-token".to_string()
                }
                crate::connect_users_routes::SetPasswordActor::Session { username, .. } => {
                    format!("user:{username}")
                }
            };
            // argon2 re-hash — spawn_blocking.
            let reply = crate::rt::spawn_blocking(move || {
                crate::connect_users_routes::set_password_reply(&actor, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::connect_users_routes::SetPasswordReply {
                response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
                facts: None,
            });
            let r = reply.response;
            let outcome = if r.status.starts_with("200") {
                "ok".to_string()
            } else {
                format!("rejected:{}", r.status.split_whitespace().next().unwrap_or("?"))
            };
            k2_core::log_debug!(
                "[daemon/auth] set-password target={target_for_audit} actor={actor_for_audit} \
                 outcome={outcome} ingress={}",
                ingress.as_str()
            );
            let event = k2_core::auth_audit::AuditEvent::new(
                "set-password",
                &target_for_audit,
                outcome,
                ingress.as_str(),
                "-",
                if web_client_header { "web" } else { "api" },
            )
            .with_actor(&actor_for_audit);
            // 0.46.18: a reset that landed says whether it is temporary
            // and whether it was the caller's own login.
            match reply.facts {
                Some(facts) => {
                    if let Err(e) = k2_core::auth_audit::try_record_detail(&event, facts.audit_detail()) {
                        k2_core::log_debug!("[auth_audit] WARN could not append audit record: {e}");
                    }
                }
                None => k2_core::auth_audit::record(&event),
            }
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/users/unlock" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            // Same gate as set-password. Do not call handle_set_password_as.
            let actor = super::http::set_password_actor(&query, state.token.as_str());
            if actor.is_none() {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::connect_users_routes::handle_unlock(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/users/set-disabled" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let actor_role = match super::http::require_manage(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                Some(r) => r,
                None => return DispatchOutcome::Done,
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = device_pair::set_disabled_audited(actor_role, &query, state.token.as_str(), ingress, web_client_header, body_bytes).await;
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/users/set-role — CHANGE-ROLES is OWNER-ONLY (K2SO #629).
        // Gated to the owner token OR an Owner-role session (can_change_roles).
        // A managing Admin reaches the other routes but NOT this one.
        "/cli/users/set-role" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // Owner token, an Owner login, or (0.46.10, Q1/V8) an Admin
            // login, which the handler holds to Member <-> Voice & Chat only.
            let actor_role = super::http::actor_role(&query, state.token.as_str());
            let Some(actor_role) = actor_role.filter(|r| k2_core::connect_users::can_manage_users(*r)) else {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let actor_for_audit = if super::http::token_is_owner(&query, state.token.as_str()) {
                "owner-token".to_string()
            } else {
                super::http::extract_token(&query)
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|u| format!("user:{u}"))
                    .unwrap_or_else(|| "-".to_string())
            };
            let target_for_audit = crate::connect_users_routes::login_body_username(&body_bytes);
            // Making an owner with the owner token runs this computer's own
            // user check (up to two minutes on a prompt): off the accept loop.
            let by_owner_token = super::http::token_is_owner(&query, state.token.as_str());
            let (r, changed) = crate::rt::spawn_blocking(move || {
                crate::connect_users_routes::handle_set_role_audited(actor_role, by_owner_token, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| (crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")), None));
            // V7: every role change writes one line, {from, to}.
            let outcome = match &changed {
                Some((_, from, to)) => format!("{}->{}", from.as_wire(), to.as_wire()),
                None => format!("rejected:{}", r.status.split_whitespace().next().unwrap_or("?")),
            };
            k2_core::auth_audit::record(
                &k2_core::auth_audit::AuditEvent::new(
                    "set-role",
                    &target_for_audit,
                    outcome,
                    ingress.as_str(),
                    "-",
                    if web_client_header { "web" } else { "api" },
                )
                .with_actor(&actor_for_audit),
            );
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/users/set-shares (0.46.10): a Voice & Chat only login's
        // shared agents and Gardens. Owner token or an Admin/Owner login;
        // the handler applies `can_act_on` to the target.
        "/cli/users/set-shares" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let actor_role = super::http::actor_role(&query, state.token.as_str());
            let Some(actor_role) = actor_role.filter(|r| k2_core::connect_users::can_manage_users(*r)) else {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let target_for_audit = crate::connect_users_routes::login_body_username(&body_bytes);
            // L9: who changed the shares.
            let actor_for_audit = if super::http::token_is_owner(&query, state.token.as_str()) {
                "owner-token".to_string()
            } else {
                super::http::extract_token(&query)
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|u| format!("user:{u}"))
                    .unwrap_or_else(|| "-".to_string())
            };
            let r = crate::rt::spawn_blocking(move || crate::connect_users_routes::handle_set_shares(actor_role, &body_bytes))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            k2_core::auth_audit::record(
                &k2_core::auth_audit::AuditEvent::new(
                    "set-shares",
                    &target_for_audit,
                    if r.status.starts_with("200") { "ok".to_string() } else { format!("rejected:{}", r.status.split_whitespace().next().unwrap_or("?")) },
                    ingress.as_str(),
                    "-",
                    if web_client_header { "web" } else { "api" },
                )
                .with_actor(&actor_for_audit),
            );
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/users/set-can-clone — Settings → Admin Access → "Can
        // clone" (prd-clone-carries-threads-and-vault-v1 CL23). Owner-only,
        // the set-role gate (owner token or an Owner-role login).
        "/cli/users/set-can-clone" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let actor_role = super::http::actor_role(&query, state.token.as_str());
            if !actor_role.map(k2_core::connect_users::can_change_roles).unwrap_or(false) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let target_for_audit = crate::connect_users_routes::login_body_username(&body_bytes);
            let r = crate::connect_users_routes::handle_set_can_clone(&body_bytes);
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                "set-can-clone",
                &target_for_audit,
                if r.status.starts_with("200") { "ok".to_string() } else { format!("rejected:{}", r.status.split_whitespace().next().unwrap_or("?")) },
                ingress.as_str(),
                "-",
                if web_client_header { "web" } else { "api" },
            ));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // ── K2SO #620 — password policy ─────────────────────────────────
        //
        // GET /cli/users/policy — AUTHORIZED (owner OR connect-user
        // session). Lets the self-service portal read the active password
        // requirements to render the hint + client-side validate. Resolve
        // identity like /cli/auth/whoami: owner token first, then a live
        // connect-user session; anything else → 403.
        //
        // POST /cli/users/policy — OWNER-ONLY (mutates the auth boundary's
        // policy). `token_is_owner` gates it; a connect-user session is
        // rejected. Method-gated below (top-level dispatch lets a GET
        // through on POST-allowlisted routes — we branch on `is_post`).
        "/cli/users/policy" => {
            if is_post {
                // OWNER-ONLY write.
                if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                    return DispatchOutcome::Done;
                }
                let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
                let r = crate::connect_users_routes::handle_set_policy(&body_bytes);
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            } else {
                // AUTHORIZED read (owner OR connect-user session).
                let _ = stream.read(&mut buf).await;
                let tok = super::http::extract_token(&query).unwrap_or("");
                let authorized = (!tok.is_empty()
                    && super::http::ct_eq_token(tok, state.token.as_str()))
                    || k2_core::connect_users::validate_session(tok).is_some();
                if !authorized {
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        r#"{"error":"invalid or missing token"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
                let r = crate::connect_users_routes::handle_get_policy();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            }
        }
        // GET /cli/users/audit?tail=N — the last N auth-audit records (PRD
        // connect-login-edge-only L3). OWNERSHIP tier: owner token OR an
        // Owner-ROLE session (`owner_role_identity`); Admin/Member 403.
        // GET-only: the path is NOT in `post_allowed`, so the top-level
        // method guard 405s a POST before this arm; the explicit check
        // below is the belt to that brace.
        "/cli/users/audit" => {
            let _ = stream.read(&mut buf).await;
            if is_post {
                super::http::send_response(
                    &mut *stream,
                    "405 Method Not Allowed",
                    "application/json",
                    r#"{"error":"method not allowed for this route"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            if super::http::owner_role_identity(&query, state.token.as_str()).is_none() {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            let r = crate::connect_users_routes::handle_audit_tail(
                params.get("tail").map(String::as_str),
            );
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /cli/users — list accounts (redacted views; no hashes).
        // K2SO #629: read-side of user management → owner token OR a
        // managing (Admin|Owner) session via `require_manage`. A Member or
        // unknown token is drained+403'd; a GET needs no body.
        "/cli/users" => {
            if super::http::require_manage(&mut *stream, &mut buf, &query, state.token.as_str()).await.is_none() {
                return DispatchOutcome::Done;
            }
            let _ = stream.read(&mut buf).await;
            let r = crate::connect_users_routes::handle_list();
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // ── K2SO #617 — connect-user auth entry ─────────────────────────
        //
        // POST /cli/auth/login — PUBLIC (NO token gate). This is how a
        // remote connect-user trades username+password for a session
        // token over the tunnel. On failure it returns a generic 401 and
        // we add a fixed delay (below) to blunt online brute force.
        // POST-gated so a stray GET can't probe credentials.
        //
        // Hosted web path (PRD §2.3): when the client signals web mode
        // (`X-K2-Client: web` header OR body `"web": true`), a successful
        // login ALSO sets `Set-Cookie: k2_session=<session_token>; HttpOnly;
        // SameSite=Strict; Path=/; Max-Age=<session TTL>` (+ `Secure` when
        // the request is HTTPS / X-Forwarded-Proto: https). Cookie value is
        // the same connect-users session token returned in the JSON body —
        // NEVER the owner daemon token.
        "/cli/auth/login" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // The tunnel gate above may already have consumed the body (it
            // needed the bytes for the attestation hash) — read exactly once.
            let body_bytes = match pre_read_body.take() {
                Some(b) => b,
                None => super::http::read_post_body(&mut *stream, &mut buf).await,
            };
            // Peek the optional body `web: true` flag before the body is
            // moved into spawn_blocking (header already captured above).
            let peeked = serde_json::from_slice::<serde_json::Value>(&body_bytes).ok();
            let web_from_body = peeked
                .as_ref()
                .and_then(|v| v.get("web").and_then(|w| w.as_bool()))
                .unwrap_or(false);
            let web_mode = web_client_header || web_from_body;
            // 0.47.1 (login-as-device-v1): a device login never sets the
            // `k2_session` cookie (a phone's credential is a Bearer, as a
            // pair's), and a browser page's one is refused (F5).
            let device_login = peeked.as_ref().and_then(|v| v.get("device")).is_some_and(|d| !d.is_null());
            let browser_shaped = super::http::pair_request_is_browser_shaped(&headers_blob);
            // T1 — per-IP cap AFTER the 144 unsigned-tunnel 404, BEFORE
            // argon2. Loopback is skipped (T3). LAN keys on the peer;
            // attested tunnel on the edge-signed IP; `any`-mode unattested
            // tunnel on the shared tunnel bucket (LM2). Forwarded headers
            // never pick the bucket on the tunnel (LM1).
            let limiter = &state.login_limiter;
            let trusted_proxies = trusted_proxies_from_env();
            let relay_ip = relay_client_ip(ingress, stream);
            let throttle_key = login_throttle_key(
                ingress,
                attested.as_ref().map(|a| a.ip.as_str()),
                peer_ip(stream),
                &headers_blob,
                &trusted_proxies,
                relay_ip,
            );
            // LM4 — only logins with no trustworthy client address count
            // toward (and are refused by) the global failed-login ceiling.
            // Edge-attested and desktop logins never are.
            let anonymous = login_client_trust(
                ingress,
                attested.as_ref().map(|a| a.ip.as_str()),
                peer_ip(stream),
                &headers_blob,
                &trusted_proxies,
                relay_ip,
            )
            .under_global_ceiling();
            if let Some((bucket, limit, throttle_ip)) = throttle_key.connect_bucket() {
                if limiter.check_and_record_with_limit(&bucket, limit, limiter.now())
                    == crate::login_throttle::Verdict::Limited
                {
                    let audit_ingress = match &attested {
                        Some(att) => format!("edge:{}", att.kid),
                        None => ingress.as_str().to_string(),
                    };
                    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                        "login",
                        &crate::connect_users_routes::login_body_username(&body_bytes),
                        "rate_limited",
                        audit_ingress,
                        throttle_ip,
                        if web_mode { "web" } else { "api" },
                    ));
                    super::http::send_login_rate_limited(&mut *stream).await;
                    return DispatchOutcome::Done;
                }
            }
            if anonymous
                && limiter.global_ceiling_reached(crate::login_throttle::Door::Connect, limiter.now())
            {
                let audit_ingress = match &attested {
                    Some(att) => format!("edge:{}", att.kid),
                    None => ingress.as_str().to_string(),
                };
                k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                    "login",
                    &crate::connect_users_routes::login_body_username(&body_bytes),
                    "rate_limited",
                    audit_ingress,
                    "-".to_string(),
                    if web_mode { "web" } else { "api" },
                ));
                super::http::send_login_rate_limited(&mut *stream).await;
                return DispatchOutcome::Done;
            }
            // 0.46.20: the lockout counts per (login, the throttle's client
            // address); a known-device cookie passes the all-address lock.
            let (lock_ip, via_edge): (Option<String>, bool) = (throttle_key.connect_bucket().map(|(_, _, ip)| ip.to_string()), attested.is_some());
            let known = crate::signin_lock::known_for(k2_core::signin_guard::Door::Connect, &headers_blob);
            // 0.47.2 M1: a second-step token is good only on this ingress.
            let login_ingress = if attested.is_some() { "edge".to_string() } else { ingress.as_str().to_string() };
            // argon2 verify is slow + happens regardless of outcome
            // (anti-enumeration) — spawn_blocking off the accept loop.
            let reply = crate::rt::spawn_blocking(move || {
                crate::connect_users_routes::handle_login_full(&body_bytes, lock_ip.as_deref(), known.as_deref(), via_edge, browser_shaped, &login_ingress)
            })
            .await
            .unwrap_or_else(|e| crate::connect_users_routes::LoginReply {
                response: crate::cli_response::CliResponse::internal_error(format!(
                    "worker join: {e}"
                )),
                user: String::new(),
                outcome: "error",
            });
            // PRD connect-login-edge-only L1/G6: every attempt is audited.
            // Attested (edge) logins carry the edge-asserted client IP and
            // the signing kid; everything else is tagged by listener.
            let (audit_ingress, audit_ip) = match &attested {
                Some(att) => (format!("edge:{}", att.kid), att.ip.clone()),
                // 0.46.3: an unattested tunnel login carries the address
                // the relay saw, when there is one.
                None => (
                    ingress.as_str().to_string(),
                    relay_ip.map(|ip| ip.to_string()).unwrap_or_else(|| "-".to_string()),
                ),
            };
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                "login",
                &reply.user,
                reply.outcome,
                audit_ingress,
                audit_ip,
                if web_mode { "web" } else { "api" },
            ));
            let r = reply.response;
            // A lock (423) is a refused login too: same ceiling, same delay.
            let refused = r.status.starts_with("401") || r.status.starts_with("423");
            if anonymous && refused {
                limiter.record_global_failure(crate::login_throttle::Door::Connect, limiter.now());
            }
            // Fixed failure delay on the refused path so successful logins
            // stay snappy. The per-IP cap (T1, above) is the limiter;
            // this stacks a deterministic floor on remaining 401s. The
            // argon2 work already adds ~tens of ms.
            if refused {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            // Retry-After on a lock; on a 200 the known-device cookie, and
            // in web mode the k2_session cookie (the JSON `token`).
            let extra = crate::signin_lock::connect_login_headers(&r, web_mode && !device_login, request_secure);
            super::http::send_response_with_headers(
                &mut *stream,
                r.status,
                r.content_type,
                &r.body,
                &extra,
            )
            .await;
            // 0.47.1 (login-as-device-v1): a phone that signed in with the
            // password gets the same notice a pairing does (after the reply,
            // so the phone never waits on it).
            if device_login {
                if let Some((user, name)) = crate::connect_device_routes::device_login_notice_target(r.status, &r.body) {
                    let at = chrono::Utc::now();
                    let _ = crate::rt::spawn_blocking(move || crate::connect_device_routes::notify_signed_in_as_phone(&user, &name, at)).await;
                }
            }
        }
        // POST /cli/skin/auth/exchange (0.46.9, catalog auth.exchange): an
        // App's server swaps a sign-in door code for the person's pass on
        // its gateway link. The App is the link's; off a link: 404 (a
        // server elsewhere uses /v1/apps/<id>/auth/exchange with its key).
        crate::apps::auth_door::LINK_EXCHANGE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let link_app = if ingress == Ingress::App { crate::apps::gateway::current().map(|l| l.service_id.clone()) } else { None };
            let r = match link_app {
                Some(app) => crate::rt::spawn_blocking(move || crate::apps::auth_door::exchange_response(&app, &body_bytes))
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))),
                None => crate::cli_response::CliResponse::not_found(),
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /cli/skin/auth/door (0.46.11, catalog auth.doorStatus): an
        // App's server reads whether the sign-in door is on for its own App
        // and on which of its hosts. The App is the link's (never one the
        // caller names); a guest's session is not_exposed; off a link: 404,
        // like the exchange.
        crate::apps::auth_door::LINK_STATUS => {
            let _ = stream.read(&mut buf).await;
            let link = if ingress == Ingress::App { crate::apps::gateway::current() } else { None };
            let r = match link {
                None => crate::cli_response::CliResponse::not_found(),
                Some(link) => match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass) {
                    Some(pass) if !pass.session => {
                        let (app_id, svc) = (link.app_id.clone(), link.service_id.clone());
                        crate::rt::spawn_blocking(move || crate::apps::auth_door::door_status_response(&app_id, &svc))
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")))
                    }
                    Some(_) => crate::apps::auth_door::door_status_not_exposed(),
                    None => crate::skin_routes::revoked_skin_response(),
                },
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/skin/login — PUBLIC (NO token gate). Exact arm before
        // the `/cli/skin*` prefix so the roster stays owner-gated.
        "/cli/skin/login" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let content_type = headers_blob
                .lines()
                .find_map(|line| {
                    let colon = line.find(':')?;
                    let (name, rest) = line.split_at(colon);
                    if name.eq_ignore_ascii_case("content-type") {
                        Some(rest[1..].trim().to_string())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            let mut body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // Runtime 0.46.1 door: a guest login through an App's link is
            // bound to that App and throttled per (App, guest) failure, by
            // the App's own failure ceiling and link-wide
            // (`apps::gateway::link_login`).
            let mut link_keys = None;
            if ingress == Ingress::App {
                // PB-G3 (0.46.8): the visitor the App's server forwards
                // (`X-K2-Client-IP`), a bucket key only.
                let visitor = crate::apps::gateway::link_visitor(&headers_blob);
                match crate::apps::gateway::link_login(&state.login_limiter, &body_bytes, &content_type, visitor) {
                    Some(crate::apps::gateway::LinkLogin::Proceed { body, keys }) => {
                        body_bytes = body;
                        link_keys = Some(keys);
                    }
                    Some(crate::apps::gateway::LinkLogin::Refuse { status, body }) => {
                        super::http::send_response(&mut *stream, status, "application/json", &body).await;
                        return DispatchOutcome::Done;
                    }
                    None => {}
                }
            }
            // Same 5/300s delay as Connect, BEFORE dummy argon2 /
            // `check_and_record_login`. Skin keys are `"skin:" + ip` in
            // their own table so a Connect spray does not 429 skin guests.
            // 429 does not bump `login_lockouts` and does not sleep 500ms.
            // The bucket never comes from a header on the tunnel (LM1).
            let limiter = &state.login_limiter;
            let trusted_proxies = trusted_proxies_from_env();
            let relay_ip = relay_client_ip(ingress, stream);
            let throttle_key = skin_login_throttle_key(
                ingress,
                peer_ip(stream),
                &headers_blob,
                &trusted_proxies,
                relay_ip,
            );
            if let Some(bucket) = throttle_key.skin_bucket() {
                if limiter.check_and_record(&bucket, limiter.now())
                    == crate::login_throttle::Verdict::Limited
                {
                    super::http::send_login_rate_limited(&mut *stream).await;
                    return DispatchOutcome::Done;
                }
            }
            // LM4 — global failed-login ceiling for anonymous app logins
            // only (no trustworthy client address), its own budget so an
            // app-login spray cannot close Connect. A login through an
            // App's link has that App's own failure ceiling instead
            // (0.46.6), so one App's flood never closes the others.
            let anonymous = skin_login_under_box_ceiling(
                skin_login_client_trust(ingress, peer_ip(stream), &headers_blob, &trusted_proxies, relay_ip),
                link_keys.is_some(),
            );
            if anonymous
                && limiter.global_ceiling_reached(crate::login_throttle::Door::Skin, limiter.now())
            {
                super::http::send_login_rate_limited(&mut *stream).await;
                return DispatchOutcome::Done;
            }
            // 0.46.4: the App whose link this login came through (a test
            // guest signs in only there; `skin::test_guests`).
            let link_app = if ingress == Ingress::App { crate::apps::gateway::current().map(|l| l.service_id.clone()) } else { None };
            // app-user-profile §3.7: the session list's coarse client label.
            let user_agent = headers_blob.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case("user-agent").then(|| v.trim().chars().take(512).collect::<String>())
            });
            // 0.46.20: the lockout's client (the throttle's vouched address, or
            // on a link the App-named visitor scoped to the App) and device.
            let visitor = crate::apps::gateway::link_visitor(&headers_blob);
            let lock_ip = crate::signin_lock::app_client_key(throttle_key.connect_bucket().map(|b| b.2).as_deref(), link_app.as_deref(), visitor);
            let known = crate::signin_lock::known_for(k2_core::signin_guard::Door::App, &headers_blob);
            let (r, account) = crate::rt::spawn_blocking(move || {
                crate::signin_lock::app_login(&body_bytes, &content_type, link_app.as_deref(), user_agent.as_deref(), lock_ip.as_deref(), known.as_deref())
            })
            .await
            .unwrap_or_else(|e| (crate::skin_routes::SkinLoginReply {
                response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
                token: None,
                location: None,
                retry_after: None,
            }, None));
            // A locked login (423) is a refused login too: same ceiling
            // and the same 500 ms as a 401.
            let refused =
                r.response.status.starts_with("401") || r.response.status.starts_with("423");
            if anonymous && refused {
                limiter.record_global_failure(crate::login_throttle::Door::Skin, limiter.now());
            }
            if let (true, Some(k)) = (refused, link_keys.as_ref()) {
                crate::apps::gateway::link_login_refused(limiter, k);
            }
            if refused {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            // Retry-After on a lock; on a success the session cookie, the
            // form's Location and the known-device cookie.
            let extra = crate::signin_lock::app_login_headers(&r, account.as_deref(), request_secure);
            super::http::send_response_with_headers(
                &mut *stream,
                r.response.status,
                r.response.content_type,
                &r.response.body,
                &extra,
            )
            .await;
        }
        // POST /cli/skin/logout — session k2skn_ only (session=1). Static
        // partner keys 403 and stay live. Always clear the skin cookie.
        "/cli/skin/logout" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let presented = super::http::extract_token(&query).map(str::to_string);
            let r = crate::rt::spawn_blocking(move || {
                crate::skin_routes::handle_logout(presented.as_deref())
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            let clear = super::http::skin_session_cookie_clear_lines(request_secure);
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, &clear).await;
        }
        // POST /cli/skin/password/forgot — owner | platform --name.
        // Exact arm before `/cli/skin*` so the roster prefix cannot 403
        // platform mint or let 2.2 agents mint mail tokens.
        "/cli/skin/password/forgot" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let query = query.clone();
            let owner = state.token.as_str().to_string();
            // Resolved here, on the request's task: an App's link pass
            // resolves only on its own link (task-local), which a blocking
            // thread can't see.
            let pass = super::http::extract_token(&query)
                .filter(|t| k2_core::skin::is_skin_token(t))
                .and_then(crate::apps::gateway::resolve_pass);
            let r = crate::rt::spawn_blocking(move || {
                crate::skin_routes::handle_password_forgot(&body_bytes, &query, &owner, pass)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/email/events — the local mail server's delivery webhook
        // (Email Notifications part 2, N6; EN-A25/EN-A27). NO token: the
        // loopback listener (never proxied, tunnelled or LAN) plus a valid
        // HMAC `X-Signature` over the body are the credential. See
        // `email_notify::webhook`.
        crate::email_notify::webhook::EVENTS_PATH => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::email_notify::webhook::MAX_BODY).await {
                Ok(b) => b,
                Err(refused) => {
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        r#"{"ok":false,"error":{"code":"too_large","hint":"a webhook batch is at most 2 MiB"}}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let loopback = ingress == Ingress::Loopback;
            let head = headers_blob.clone();
            let r = crate::rt::spawn_blocking(move || crate::email_notify::webhook::handle(loopback, &head, &body))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // /cli/email/verify and /cli/email/stop — PUBLIC: Email
        // Notifications' confirm and stop pages (part 2, slice V). The token
        // is the credential. A GET only renders (link scanners follow GETs);
        // only a POST confirms or stops (RFC 8058 one-click for stop). Pages
        // load nothing and run no script. See `email_notify::verify`.
        p if crate::email_notify::verify::is_public_page(p) => {
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let p_owned = p.to_string();
            let q = query.to_string();
            let page = crate::rt::spawn_blocking(move || {
                if is_post {
                    crate::email_notify::verify::page_post(&p_owned, &q, &body_bytes)
                } else {
                    crate::email_notify::verify::page_get(&p_owned, &q)
                }
            })
            .await
            .unwrap_or_else(|_| crate::email_notify::verify::Page { status: "500 Internal Server Error", html: String::new() });
            if page.status.starts_with("404") {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            let _ = stream.write_all(crate::email_notify::verify::page_response(&page).as_bytes()).await;
            let _ = stream.flush().await;
        }
        // GET /cli/skin/password/set — PUBLIC: K2's own set-password page
        // (agent-app-users). Fixed bundled bytes; the token rides the
        // #fragment, so this request carries none.
        crate::skin_gateway::SET_PASSWORD_PATH => {
            let _ = stream.read(&mut buf).await;
            if is_post {
                super::http::send_response(&mut *stream, "405 Method Not Allowed", "application/json", r#"{"error":"method not allowed for this route"}"#).await;
            } else {
                super::http::send_response(&mut *stream, "200 OK", "text/html; charset=utf-8", crate::skin_gateway::set_password_html()).await;
            }
        }
        // POST /cli/skin/password/reset — PUBLIC (no token gate). Ignore
        // presented auth. 500 ms on 401 like login. Does not mint a session.
        "/cli/skin/password/reset" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // app-user-profile P0 (vs-live U5 d, U21): the reset door's own
            // per-client budget and anonymous ceiling, before any argon2.
            let trusted_proxies = trusted_proxies_from_env();
            let relay_ip = relay_client_ip(ingress, stream);
            let link_app = if ingress == Ingress::App { crate::apps::gateway::current().map(|l| l.service_id.clone()) } else { None };
            let anonymous = match reset_door_admit(
                &state.login_limiter,
                ingress,
                peer_ip(stream),
                &headers_blob,
                &trusted_proxies,
                relay_ip,
                link_app.as_deref(),
            ) {
                Some(anonymous) => anonymous,
                None => {
                    super::http::send_login_rate_limited(&mut *stream).await;
                    return DispatchOutcome::Done;
                }
            };
            let r = crate::rt::spawn_blocking(move || {
                crate::skin_routes::handle_password_reset(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            if r.status.starts_with("401") {
                if anonymous {
                    state.login_limiter.record_global_failure(crate::login_throttle::Door::Reset, state.login_limiter.now());
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/skin/password/change — session k2skn_ only (session=1).
        // The pass resolves on this task (an App's link admits only a guest
        // session of that App, AR50). A wrong current password: 500 ms, like
        // login; too many: 429 with Retry-After (app-user-profile P0).
        "/cli/skin/password/change" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let presented = super::http::extract_token(&query).map(str::to_string);
            let pass = presented
                .as_deref()
                .filter(|t| k2_core::skin::is_skin_token(t))
                .and_then(crate::apps::gateway::resolve_pass);
            let r = crate::rt::spawn_blocking(move || {
                crate::skin_routes::handle_password_change(&body_bytes, presented.as_deref(), pass)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            if r.status.starts_with("401") {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            send_with_retry_after(&mut *stream, &r).await;
        }
        // GET /cli/presence/roster — S1 (presence/multiplayer arc).
        // AUTHORIZED (owner OR connect-user session) — same gate as
        // /cli/auth/whoami. Read-only snapshot of the live presence
        // registry; returns `{ "roster": [...] }`, byte-identical in
        // shape to the `presence_changed` event payload so a client can
        // reconcile on `hello` (the ActiveChanged snapshot convention).
        // GET-only: it mutates nothing, so a stray POST gets an explicit
        // 405 rather than silently reading.
        "/cli/presence/roster" => {
            if is_post {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let r = crate::cli_response::CliResponse {
                    status: "405 Method Not Allowed",
                    content_type: "application/json",
                    body: r#"{"error":"GET required"}"#.to_string(),
                };
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let _ = stream.read(&mut buf).await;
            let tok = super::http::extract_token(&query).unwrap_or("");
            let authorized = (!tok.is_empty()
                && super::http::ct_eq_token(tok, state.token.as_str()))
                || k2_core::connect_users::validate_session(tok).is_some();
            if !authorized {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let r = crate::presence::handle_roster();
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /cli/presence/summary — Home P1. Per workspace: how many
        // people are present and who (owner display name / usernames),
        // folded from the SAME live registry as the roster. A client's
        // Home status poll calls it with its saved login for a server it
        // has no socket on. `/boot-status` stays public and never carries
        // this. Same gate as the roster: owner token OR a live
        // connect-user session — app/skin passes (`k2skn_`) and agent
        // passports are neither, so they 403. GET-only (405 on POST).
        "/cli/presence/summary" => {
            if is_post {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "405 Method Not Allowed",
                    "application/json",
                    r#"{"error":"GET required"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let _ = stream.read(&mut buf).await;
            let tok = super::http::extract_token(&query).unwrap_or("");
            let owner = !tok.is_empty() && super::http::ct_eq_token(tok, state.token.as_str());
            // agent-unread-tickets-v1: the caller's unread / tickets are
            // keyed by the login this credential is (never a param).
            // L6: the login and its role from one read; an unreadable store
            // is a 503, never the full summary.
            let session = if owner { None } else { k2_core::connect_users::validate_session_role(tok) };
            if !owner && session.is_none() && super::route_policy::session_shaped_and_unreadable(tok) {
                let r = super::route_policy::role_unreadable();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let voice_chat = session.as_ref().is_some_and(|(_, r)| *r == k2_core::connect_users::Role::VoiceChat);
            let username = session.map(|(u, _)| u);
            if !owner && username.is_none() {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // prd-voice-chat-only-members-v1 V3: a Voice & Chat only login
            // gets the empty summary and nothing is read (an older client's
            // Home pool treats a 403 here as a dead login and signs in again).
            if voice_chat {
                super::http::send_response(
                    &mut *stream,
                    "200 OK",
                    "application/json",
                    r#"{"workspaces":[],"agentActivity":[],"activeProjectIds":[]}"#,
                )
                .await;
                return if client_wants_close { DispatchOutcome::Done } else { DispatchOutcome::KeepAlive };
            }
            let r = crate::rt::spawn_blocking(move || crate::presence::handle_summary(owner, username))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/presence/kick — S3 (presence/multiplayer arc). Kick a
        // connected user: revoke their persisted sessions (durable) + fire
        // their live WS close handles (immediate). Gated like
        // /cli/users/set-disabled: `require_manage` (owner token OR a
        // managing Admin/Owner session) resolves the actor role, and the
        // handler enforces the kick matrix (`can_act_on` + admins can't
        // kick admins) against the target. POST-gated per
        // feedback_post_only_route_guards.
        "/cli/presence/kick" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let actor_role = match super::http::require_manage(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                Some(r) => r,
                None => return DispatchOutcome::Done,
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::presence::handle_kick(actor_role, &body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /cli/whoami — cell identity (canonical | sidecar). Dual-auth:
        // owner/connect-user (TCP fallback via env/query) OR scoped hook.
        // Distinct from /cli/auth/whoami (connect-user role).
        "/cli/whoami" => {
            let _ = stream.read(&mut buf).await;
            let (auth_ok, scoped_principal) = token_or_scoped_hook_auth(
                "/cli/whoami",
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            if !auth_ok {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let mut params = super::http::parse_params(&path, &query);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            if let Some(v) = {
                let presented = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| super::http::extract_token(&query));
                presented.and_then(|t| crate::session_token::require_hook(t, "/cli/whoami"))
            } {
                params.insert("cell_session_id".to_string(), v.session_id);
            }
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::cli::dispatch("/cli/whoami", &params)
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // GET /cli/auth/whoami — AUTHORIZED (owner OR connect-user). Lets
        // a client confirm its session + learn whether it's the owner.
        // We resolve identity here: owner token first, then a live
        // connect-user session. An unrecognized token is rejected.
        // POST /cli/auth/mfa/verify — PUBLIC (the second step of a
        // sign-in, 0.47.2 M1, dark: 404 while `connectMfa` is off). The same
        // ingress rule, per-address throttle, global ceiling and failure
        // delay as /cli/auth/login; the code counts in the sign-in lockout.
        p if p == crate::connect_mfa::VERIFY => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = match pre_read_body.take() {
                Some(b) => b,
                None => super::http::read_post_body(&mut *stream, &mut buf).await,
            };
            let web_mode = web_client_header
                || serde_json::from_slice::<serde_json::Value>(&body_bytes)
                    .ok()
                    .and_then(|v| v.get("web").and_then(|w| w.as_bool()))
                    .unwrap_or(false);
            let limiter = &state.login_limiter;
            let trusted_proxies = trusted_proxies_from_env();
            let relay_ip = relay_client_ip(ingress, stream);
            let throttle_key = login_throttle_key(ingress, attested.as_ref().map(|a| a.ip.as_str()), peer_ip(stream), &headers_blob, &trusted_proxies, relay_ip);
            let anonymous = login_client_trust(ingress, attested.as_ref().map(|a| a.ip.as_str()), peer_ip(stream), &headers_blob, &trusted_proxies, relay_ip)
                .under_global_ceiling();
            let (audit_ingress, audit_ip) = match &attested {
                Some(att) => (format!("edge:{}", att.kid), att.ip.clone()),
                None => (ingress.as_str().to_string(), relay_ip.map(|ip| ip.to_string()).unwrap_or_else(|| "-".to_string())),
            };
            let limited = throttle_key.connect_bucket().is_some_and(|(bucket, limit, _)| {
                limiter.check_and_record_with_limit(&bucket, limit, limiter.now()) == crate::login_throttle::Verdict::Limited
            }) || (anonymous && limiter.global_ceiling_reached(crate::login_throttle::Door::Connect, limiter.now()));
            if limited {
                k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("mfa-verify", "", "rate_limited", audit_ingress, audit_ip, if web_mode { "web" } else { "api" }));
                super::http::send_login_rate_limited(&mut *stream).await;
                return DispatchOutcome::Done;
            }
            let lock_ip = throttle_key.connect_bucket().map(|(_, _, ip)| ip.to_string());
            let known = crate::signin_lock::known_for(k2_core::signin_guard::Door::Connect, &headers_blob);
            let mfa_ingress = if attested.is_some() { "edge".to_string() } else { ingress.as_str().to_string() };
            let reply = crate::rt::spawn_blocking(move || {
                let secrets = crate::vault::auth_factors::VaultFactorSecrets::default();
                let server_name = crate::boot_status::public_host().unwrap_or_else(|| "this server".to_string());
                let cx = crate::connect_mfa::Cx {
                    secrets: &secrets,
                    now: k2_core::signin_guard::now_secs(),
                    ip: lock_ip.as_deref(),
                    known_for: known.as_deref(),
                    ingress: &mfa_ingress,
                    server_name: &server_name,
                };
                crate::connect_mfa::handle_verify(&body_bytes, &cx)
            })
            .await
            .unwrap_or_else(|e| crate::connect_mfa::Reply {
                response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
                user: String::new(),
                outcome: "error",
            });
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("mfa-verify", &reply.user, reply.outcome, audit_ingress, audit_ip, if web_mode { "web" } else { "api" }));
            let r = reply.response;
            let refused = r.status.starts_with("401") || r.status.starts_with("423");
            if anonymous && refused {
                limiter.record_global_failure(crate::login_throttle::Door::Connect, limiter.now());
            }
            if refused {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let extra = crate::signin_lock::connect_login_headers(&r, web_mode, request_secure);
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, &extra).await;
        }
        // POST /cli/auth/mfa/begin and /cli/auth/mfa/confirm — a login's
        // own session (the owner token is refused by the handler) plus a
        // fresh password, and at begin the current authenticator's code
        // when one is set up (0.47.2 M1, dark). Every wrong password or
        // code counts in the sign-in lockout.
        p if p == crate::connect_mfa::BEGIN || p == crate::connect_mfa::CONFIRM => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let tok = super::http::extract_token(&query).unwrap_or("").to_string();
            let username = if tok.is_empty() || super::http::ct_eq_token(&tok, state.token.as_str()) {
                None
            } else {
                k2_core::connect_users::validate_session(&tok)
            };
            let relay_ip = relay_client_ip(ingress, stream);
            let trusted_proxies = trusted_proxies_from_env();
            let throttle_key = login_throttle_key(ingress, None, peer_ip(stream), &headers_blob, &trusted_proxies, relay_ip);
            let lock_ip = throttle_key.connect_bucket().map(|(_, _, ip)| ip.to_string());
            let known = crate::signin_lock::known_for(k2_core::signin_guard::Door::Connect, &headers_blob);
            let kind = ingress.as_str().to_string();
            let confirm = p == crate::connect_mfa::CONFIRM;
            let reply = crate::rt::spawn_blocking(move || {
                let secrets = crate::vault::auth_factors::VaultFactorSecrets::default();
                let server_name = crate::boot_status::public_host().unwrap_or_else(|| "this server".to_string());
                let cx = crate::connect_mfa::Cx {
                    secrets: &secrets,
                    now: k2_core::signin_guard::now_secs(),
                    ip: lock_ip.as_deref(),
                    known_for: known.as_deref(),
                    ingress: &kind,
                    server_name: &server_name,
                };
                if confirm {
                    crate::connect_mfa::handle_confirm(username, &body_bytes, &cx)
                } else {
                    crate::connect_mfa::handle_begin(username, &body_bytes, &cx)
                }
            })
            .await
            .unwrap_or_else(|e| crate::connect_mfa::Reply {
                response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
                user: String::new(),
                outcome: "error",
            });
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                if confirm { "mfa-confirm" } else { "mfa-begin" },
                &reply.user,
                reply.outcome,
                ingress.as_str(),
                relay_ip.map(|ip| ip.to_string()).unwrap_or_else(|| "-".to_string()),
                if web_client_header { "web" } else { "api" },
            ));
            if reply.response.status.starts_with("401") || reply.response.status.starts_with("423") {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            send_with_retry_after(&mut *stream, &reply.response).await;
        }
        "/cli/auth/whoami" => {
            let _ = stream.read(&mut buf).await;
            let tok = super::http::extract_token(&query).unwrap_or("");
            // K2SO #629: also return the caller's resolved role so the
            // client can gate the Users/Access UI + the role selector. The
            // owner token → Owner; a session → its stored role.
            let r = if !tok.is_empty() && super::http::ct_eq_token(tok, state.token.as_str()) {
                crate::connect_users_routes::handle_whoami(
                    None,
                    true,
                    k2_core::connect_users::Role::Owner,
                )
            } else if let Some(username) =
                k2_core::connect_users::validate_session(tok)
            {
                // V10: an unreadable role fails closed to the lowest.
                let role = k2_core::connect_users::role_for_user(&username)
                    .unwrap_or(k2_core::connect_users::Role::VoiceChat);
                crate::connect_users_routes::handle_whoami(Some(username), false, role)
            } else {
                crate::cli::CliResponse::forbidden()
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/auth/change-password — SELF-SERVICE (connect-user
        // only). Authorized by the connect-user's SESSION token (the
        // extended `token_ok` accepts it), and the actual username is
        // resolved here from `validate_session`. The OWNER (daemon token,
        // no session) resolves to None → handle_change_password returns a
        // generic 401: this route is for connect-users changing their OWN
        // password, not the owner. POST-gated. argon2 verify+re-hash is
        // slow → spawn_blocking.
        "/cli/auth/change-password" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let tok = super::http::extract_token(&query).unwrap_or("").to_string();
            // Owner token does NOT resolve to a connect-user; only a live
            // session does, or (K2 Companion 2026-11-17) a live
            // change-password ticket, which is good for this route only and
            // only while its login must change its password. A ticket is
            // taken as `Authorization: Bearer` only (0.46.18), never from
            // `?token=` or a cookie. Resolve before the blocking hop.
            let mut ticket: Option<String> = None;
            let username = if !tok.is_empty() && super::http::ct_eq_token(&tok, state.token.as_str()) {
                None
            } else if let Some(u) = k2_core::connect_users::validate_session(&tok) {
                Some(u)
            } else if super::http::pair_request_is_browser_shaped(&headers_blob) || cookie_only {
                None
            } else {
                let held = super::http::bearer_change_ticket_holder(&headers_blob);
                if held.is_some() {
                    ticket = super::http::extract_bearer(&headers_blob).map(str::to_string);
                }
                held
            };
            let audit_user = username.clone().unwrap_or_default();
            let r = crate::rt::spawn_blocking(move || {
                crate::connect_users_routes::handle_change_password(username, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            if let (Some(t), true) = (&ticket, r.status.starts_with("200")) {
                k2_core::connect_password_ticket::spend(t);
            }
            // PRD connect-login-edge-only L1: audited like login.
            let outcome = crate::connect_users_routes::change_password_audit_outcome(&r);
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                "change-password",
                &audit_user,
                outcome,
                ingress.as_str(),
                relay_client_ip(ingress, stream).map(|ip| ip.to_string()).unwrap_or_else(|| "-".to_string()),
                if web_client_header { "web" } else { "api" },
            ));
            // Fixed delay on the 401 path mirrors /cli/auth/login so the
            // self-service form can't be used as a faster brute-force
            // oracle than login itself.
            if r.status.starts_with("401") {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            send_with_retry_after(&mut *stream, &r).await;
        }
        // POST /cli/auth/logout — K2 Connect #4. Deletes the CALLER's own
        // persisted session record (per-device logout). Authorized by the
        // caller's own session token in `?token=` / Bearer / k2_session
        // cookie (effective_auth_query folded them into `query`); the OWNER
        // token has no session so it's a harmless idempotent no-op.
        // POST-gated (mutating /cli/* route → the `if !is_post { 405 }`
        // guard, per the contract). Hosted web: always clears the
        // k2_session cookie (Max-Age=0) so the browser drops it even when
        // the session was already expired server-side.
        "/cli/auth/logout" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            // Drain the (ignored) body so a half-read socket isn't left.
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let tok = super::http::extract_token(&query).unwrap_or("").to_string();
            let (r, logged_out_user) = crate::rt::spawn_blocking(move || {
                crate::connect_users_routes::handle_logout_with_user(&tok)
            })
            .await
            .unwrap_or_else(|e| {
                (
                    crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
                    None,
                )
            });
            // PRD connect-login-edge-only L1: only a logout that actually
            // removed a session is audited (an unknown token is the
            // idempotent no-op — nothing to attribute).
            if let Some(user) = logged_out_user.as_deref() {
                k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                    "logout",
                    user,
                    "ok",
                    ingress.as_str(),
                    "-",
                    if web_client_header { "web" } else { "api" },
                ));
            }
            let clear = super::http::session_cookie_clear_lines(request_secure);
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, &clear).await;
        }
        // phone-web-off (2026-10-24): Companion pairing. See
        // `crate::connect_device_routes` for the contract.
        //
        // POST /cli/auth/device/pair-code — the owner token or a login on a
        // NON-browser request mints a one-time pairing code (a browser-shaped
        // request is refused whatever the web setting, so the web app can
        // never mint a phone credential).
        p if p == crate::connect_device_routes::PAIR_CODE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = device_pair_code(
                &state.login_limiter,
                state.token.as_str(),
                &*stream,
                ingress,
                &query,
                &headers_blob,
                cookie_only,
                web_client_header,
                body_bytes,
            )
            .await;
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/auth/device/pair — PUBLIC (the code is the credential).
        // Open while web access is off (the phone's first contact may come
        // through the edge). Never sets a cookie. Audited like login.
        p if p == crate::connect_device_routes::PAIR => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = device_pair(&state.login_limiter, &*stream, ingress, &headers_blob, web_client_header, body_bytes, false).await;
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/auth/device/pair/check {code} — PUBLIC, never uses the
        // code: what it would pair as. Throttled and audited like a pair.
        p if p == crate::connect_device_routes::PAIR_CHECK => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = device_pair(&state.login_limiter, &*stream, ingress, &headers_blob, web_client_header, body_bytes, true).await;
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/auth/device/password-ticket {username, password} —
        // PUBLIC (K2 Companion 2026-11-17): a login that must change its
        // password trades the temporary one for a change-password ticket.
        // Open while web access is off; never from a browser page.
        p if p == crate::connect_device_routes::PASSWORD_TICKET => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = device_password_ticket(&state.login_limiter, &*stream, ingress, &headers_blob, web_client_header, body_bytes).await;
            send_with_retry_after(&mut *stream, &r).await;
        }
        // GET /cli/auth/devices — live paired phones (the owner: everyone's;
        // a login: its own).
        p if p == crate::connect_device_routes::DEVICES => {
            let _ = stream.read(&mut buf).await;
            let r = match device_caller(&query, state.token.as_str()) {
                None => crate::connect_device_routes::login_required(),
                Some(caller) => {
                    let current = super::http::extract_token(&query)
                        .filter(|t| !super::http::ct_eq_token(t, state.token.as_str()))
                        .and_then(k2_core::connect_users::live_session_id);
                    let mine = super::http::parse_params(&path, &query).get("mine").is_some_and(|v| v == "1" || v == "true");
                    crate::rt::spawn_blocking(move || {
                        crate::connect_device_routes::handle_devices(&caller, current.as_deref(), mine)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")))
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /cli/auth/device/pair-code/status?id=<codeId> — one code's
        // state for the actor that minted it (0.46.6 pair success; the
        // fallback for the `pair_code_changed` frame). GET only: the
        // top-level guard answers any other method 405.
        p if p == crate::connect_device_routes::CODE_STATUS => {
            let _ = stream.read(&mut buf).await;
            let r = match device_caller(&query, state.token.as_str()) {
                None => crate::connect_device_routes::login_required(),
                Some(caller) => {
                    let id = super::http::parse_params(&path, &query).get("id").cloned();
                    crate::rt::spawn_blocking(move || {
                        crate::connect_device_routes::handle_code_status(&caller, id.as_deref())
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")))
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/auth/device/keep {id, confirmToken?} (0.46.20): `device_pair::keep`.
        p if p == crate::connect_device_routes::KEEP => if !device_pair::keep(&mut *stream, &mut buf, is_post, &query, state.token.as_str(), ingress, web_client_header).await { return DispatchOutcome::Done; },
        // POST /cli/auth/device/revoke {id} — end one paired phone (the
        // owner: anyone's; a login: its own). Audited.
        p if p == crate::connect_device_routes::REVOKE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let caller = device_caller(&query, state.token.as_str());
            let actor = caller.as_ref().map(|c| c.actor());
            let (r, ended_for) = match caller {
                None => (crate::connect_device_routes::login_required(), None),
                Some(caller) => crate::rt::spawn_blocking(move || {
                    if let Some(r) = device_pair::review_remove_check(&caller, &body_bytes) { return (r, None); }
                    crate::connect_device_routes::handle_revoke(&caller, &body_bytes)
                })
                .await
                .unwrap_or_else(|e| {
                    (crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")), None)
                }),
            };
            if let Some(user) = ended_for.as_deref() {
                let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
                device_audit("device-revoke", user, "ok", ingress, &ip, web_client_header, actor.as_deref());
            }
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/claude-auth/refresh-now — Phase 2 Unit 5.
        // No body required (the refresh token comes from the local
        // Keychain / credentials file). POST instead of GET because
        // it mutates token state. Returns the same status payload
        // shape as GET /cli/claude-auth/status.
        //
        // NOTE on method gating: the top-level dispatch only rejects
        // non-GET/non-POST methods; it doesn't reject GET on a
        // POST-allowlisted route (most routes accept both today and
        // gate behavior on body-presence). For Unit 5's mutating
        // routes — which have no body — we must explicitly reject
        // GET in the handler, or a curl GET would silently install /
        // refresh / uninstall the user's launchd scheduler. Caught
        // during smoke testing.
        "/cli/claude-auth/refresh-now" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Drain whatever body the client sent so the socket
            // doesn't get half-read state. We don't use it.
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::claude_auth_host::handle_refresh_now();
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/claude-auth/install-scheduler — Phase 2 Unit 5.
        // Writes ~/.k2/claude-auth-refresh.sh + loads the
        // launchd plist (macOS) or installs the crontab entry
        // (linux). Idempotent. POST-only (see /refresh-now comment).
        "/cli/claude-auth/install-scheduler" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // It changes the server's own scheduler: people need Admin
            // (0.46.20; the table row says the same).
            if let Some(r) = login_below_admin(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::claude_auth_host::handle_install_scheduler();
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/claude-auth/uninstall-scheduler — Phase 2 Unit 5.
        // Unloads + removes the plist (macOS) or strips the
        // crontab entry (linux). Idempotent. POST-only.
        "/cli/claude-auth/uninstall-scheduler" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // It changes the server's own scheduler: people need Admin
            // (0.46.20; the table row says the same).
            if let Some(r) = login_below_admin(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::claude_auth_host::handle_uninstall_scheduler();
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/usage/subscriptions/refresh — answers the saved numbers
        // at once and checks in the background (`?wait=1`: waits for the
        // check, off this connection). GET of this path is 405 in misc_routes.
        "/cli/usage/subscriptions/refresh" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let q = query.to_string();
            let joined =
                crate::rt::spawn_blocking(move || crate::subscription_usage::handle_refresh_route(&q)).await;
            let result = match joined {
                Ok(response) => response,
                Err(_) => crate::cli_response::CliResponse::internal_error(
                    "subscription probe failed",
                ),
            };
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // GET /cli/settings/get with the OWNER daemon token: the full
        // settings, credentials included. Every other caller (a Connect
        // login of any role, an agent on its socket) falls through to
        // `crate::cli::dispatch`, which serves the redacted copy (TP4:
        // the fleet push gateway token is never shown to a Member).
        "/cli/settings/get"
            if !is_post && super::http::token_is_owner(&query, state.token.as_str()) =>
        {
            let _ = stream.read(&mut buf).await;
            let result = crate::settings_routes::handle_settings_get_unredacted();
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/settings/update — Phase 2 Unit 7a.
        // Body: arbitrary JSON object deep-merged into settings.json.
        // Method gate per feedback_post_only_route_guards memory.
        // Remote-access keys (federationEnabled / allowRemoteInstruct /
        // apiEnabled / dnsManageEnabled / agentsCanCreateConnections)
        // additionally require owner-or-admin — resolved here via the same
        // `token_is_owner_or_admin` tier the federation management routes
        // use, enforced key-aware inside the handler (a Member touching a
        // gated key gets an atomic 403; other keys keep `token_ok` behavior).
        "/cli/settings/update" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await; // noted: walls' ci.preview row reads it
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    crate::permission::walls::SETTINGS_TCP_REFUSAL_BODY,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // The write (roles, the masters' door, the redacted echo): agent_access::tcp.
            let fallback = actor_audit_fallback(crate::settings_routes::SettingsActor::from_query(&query, state.token.as_str()));
            crate::agent_access::tcp::serve_settings_update(&mut *stream, &mut buf, &query, bearer_token.as_deref(), state.token.as_str(), fallback).await;
        }
        // POST /cli/settings/reset — Phase 2 Unit 7a.
        // Restores `AppSettings::default()` and deletes the old Companion
        // password hash from the Keychain if one is left. POST (not GET)
        // so a browser refresh can't accidentally trigger it.
        // Method gate per feedback_post_only_route_guards memory.
        "/cli/settings/reset" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let _ = stream.read(&mut buf).await;
            // LM5: Owner only (route floor Owner + handler check).
            let actor = crate::settings_routes::SettingsActor::from_query(
                &query,
                state.token.as_str(),
            );
            let by = super::http::actor_label(&query, state.token.as_str(), bearer_token.as_deref())
                .unwrap_or_else(|| actor_audit_fallback(actor).to_string());
            let reset = crate::rt::spawn_blocking(move || crate::settings_routes::handle_settings_reset_as(actor, &by))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            let result = crate::settings_routes::redact_settings_response(
                reset,
                super::http::token_is_owner(&query, state.token.as_str()),
            );
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // Phase 2 Unit 3 — terminal PTY lifecycle (POST routes).
        // Each handler runs through the process-wide
        // `k2_core::terminal::shared()` TerminalManager so daemon
        // ownership is uniform. The blocking create handler is
        // dispatched via `tokio::task::spawn_blocking` (F5) since
        // posix_spawn + alacritty Term::new can stall briefly under
        // load. The non-blocking handlers (kill/resize/scroll/etc.)
        // are cheap mutex+method calls and run inline.
        //
        // Method gate: see the long-form comment on
        // `/cli/claude-auth/refresh-now`. The top-level dispatch
        // does NOT reject GET on POST-allowlisted routes — without
        // the explicit `if !is_post` guard, a curl GET could
        // silently spawn / kill a PTY.
        "/cli/terminal/create" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin starts only an agent CLI here.
            if let Some(r) = crate::session_origin::create_gate(super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let opener = crate::session_origin::opener_of(super::http::extract_token(&query), state.token.as_str());
            // F5: posix_spawn + alacritty Term::new can block; run
            // off the accept-loop thread pool.
            let r = crate::rt::spawn_blocking(move || {
                // `create` answers 200 for an id already live (it reattaches):
                // only an id that wasn't live is this call's own session.
                let id = serde_json::from_slice::<serde_json::Value>(&body_bytes)
                    .ok()
                    .and_then(|v| v.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
                    .unwrap_or_default();
                let created = !crate::session_origin::id_is_live(&id);
                let r = crate::terminal_lifecycle_routes::handle_create(&body_bytes);
                crate::session_origin::note_person_spawn(r.status, &r.body, opener.as_deref(), crate::session_origin::Door::Create, created);
                r
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/terminal/kill" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/terminal/kill", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // Kill can block briefly waiting on child reap; F5.
            let r = crate::rt::spawn_blocking(move || {
                crate::terminal_lifecycle_routes::handle_kill(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/terminal/resize" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/terminal/resize", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let r = crate::terminal_lifecycle_routes::handle_resize(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/terminal/kill-foreground" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/terminal/kill-foreground", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let r = crate::terminal_lifecycle_routes::handle_kill_foreground(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/terminal/scroll" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/terminal/scroll", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let r = crate::terminal_lifecycle_routes::handle_scroll(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/terminal/log" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::terminal_lifecycle_routes::handle_log(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // POST /cli/terminal/lifecycle-write — byte-level write for
        // TerminalManager-owned terminals. The existing
        // /cli/terminal/write (GET, in terminal_routes.rs) operates on
        // the session_map's UUID-keyed sessions; the legacy
        // arbitrary-string TerminalManager IDs need a parallel path.
        // Body: `{"id":"...","data":"..."}`.
        "/cli/terminal/lifecycle-write" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin writes only into its own terminals.
            if let Some(r) = crate::session_origin::lifecycle_write_gate(super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let r = crate::terminal_lifecycle_routes::handle_lifecycle_write(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/terminal/set-focus" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/terminal/set-focus", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let r = crate::terminal_lifecycle_routes::handle_set_focus(&body_bytes);
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // S7a (presence/multiplayer §5.5) — POST /cli/terminal/pin-size:
        // pin a v2 session's PTY to fixed cols×rows / clear the pin.
        // require_post (405 on GET, feedback_post_only_route_guards) +
        // token_ok (owner OR connect-user session; role tightening to
        // claimer-capable users lands with S4/S5). The recorded
        // `set_by` attribution is resolved from the TOKEN, never the
        // body (D3 — same rule as send-message's `from`). Handler
        // writes SQLite → spawn_blocking, like /cli/feedback/*.
        "/cli/terminal/pin-size" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let set_by = if super::http::token_is_owner(&query, state.token.as_str()) {
                "owner".to_string()
            } else {
                // token_ok passed and it isn't the owner token, so this
                // is a live connect-user session; resolve its username.
                // The unreachable-in-practice None (revoked in the gap
                // between the two checks) records the neutral "user".
                super::http::extract_token(&query)
                    .and_then(k2_core::connect_users::validate_session)
                    .unwrap_or_else(|| "user".to_string())
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin acts only on a session it may use.
            if let Some(r) = crate::session_origin::body_session_gate("/cli/terminal/pin-size", super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let r = crate::rt::spawn_blocking(move || {
                crate::terminal_routes::handle_pin_size(&body_bytes, &set_by)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Phase 2 Unit 7c — heartbeat-launchd installer routes.
        // Daemon owns its own `dev.k2.heartbeat.plist` so
        // K2 Connect (remote daemon without Tauri) can install +
        // remove the scheduler under its own GUI session. Method
        // gates are inline so a stray GET can't trigger a
        // launchctl bootstrap. See `crates/k2-core/src/heartbeats/
        // install.rs` for the install/uninstall bodies.
        "/cli/heartbeat/install-launchd" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // launchctl bootstrap can stall briefly under load; F5.
            let r = crate::rt::spawn_blocking(move || {
                crate::heartbeat_routes::handle_install_launchd(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/heartbeat/uninstall-launchd" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(move || {
                crate::heartbeat_routes::handle_uninstall_launchd(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Heartbeat S2 (D8, D11): the one switch, "Wake this computer for
        // heartbeats". On a Mac without the helper, turning it on shows
        // ONE admin dialog on that Mac (up to 2 minutes), so it runs on
        // the blocking pool. Power-helper S1: only for a local Admin or
        // Owner; anyone else gets the switch kept off and no dialog.
        "/cli/heartbeat/wake" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let caller = helper_caller(ingress, &query, state.token.as_str());
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(move || {
                crate::heartbeat_routes::handle_set_wake(&body_bytes, caller)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Heartbeat S6: Keep awake. GET reports what is really held;
        // POST sets Off / While agents are working / Always and "Also with
        // the lid closed". Power-helper S1: neither ever shows the admin
        // dialog. The macOS lid hold runs `sudo -n`, so both run on the
        // blocking pool. Only `/cli/power/helper` (Set up) can show the
        // dialog, for a local Admin or Owner.
        "/cli/power/status" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Consume the peeked request head. Without this the keep-alive
            // loop peeks the same GET again and answers it again, forever:
            // every later request on the socket then reads a power/status
            // body (0.43.0 crash: `e.harnesses`, `{} is not iterable`).
            let _ = stream.read(&mut buf).await;
            let caller = helper_caller(ingress, &query, state.token.as_str());
            let r = crate::rt::spawn_blocking(move || crate::power::keep_awake::handle_status(caller))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse {
                    status: "500 Internal Server Error",
                    content_type: "application/json",
                    body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
                });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/power/keep-awake" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let caller = helper_caller(ingress, &query, state.token.as_str());
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(move || crate::power::keep_awake::handle_set(&body_bytes, caller))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse {
                    status: "500 Internal Server Error",
                    content_type: "application/json",
                    body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
                });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Power-helper S1: Set up, the one gesture that may show the admin
        // dialog (up to 2 minutes, blocking pool). Admin floor in
        // route_policy; the handler also refuses anything but the host's
        // own loopback, because the dialog shows on the host's screen.
        "/cli/power/helper" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let caller = helper_caller(ingress, &query, state.token.as_str());
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(move || crate::power::keep_awake::handle_helper(&body_bytes, caller))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse {
                    status: "500 Internal Server Error",
                    content_type: "application/json",
                    body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
                });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        "/cli/heartbeat/apply-wake-scheduler" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // It changes the server's wake plan: people need Admin
            // (0.46.20; the table row says the same).
            if let Some(r) = login_below_admin(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(move || {
                crate::heartbeat_routes::handle_apply_wake_scheduler(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Phase 2 Unit 7c — orphan-agent sweep, refactored out of
        // src-tauri/src/commands/projects.rs's agent_mode-change
        // path. Body: `{"project_path": "/path"}`.
        "/cli/agents/archive-orphans" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // fs walk + db lock — F5.
            let r = crate::rt::spawn_blocking(move || {
                handle_archive_orphans(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Install one of claude / codex / grok / gemini when that basename
        // is missing. Exact arm + require_post, same shape as
        // archive-orphans: a GET is 405, not the /cli/ catchall 404.
        // The body only names the program; the shell command is the
        // fixed table inside k2_core, never the request.
        "/cli/agents/ensure-cli" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await { return DispatchOutcome::Done; }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(move || {
                handle_ensure_cli(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Read-only twin: which agent CLIs are installed. GET only (not on
        // the POST allowlist, so a POST is 405 above). Same token gate as
        // ensure-cli. The `--version` probes spawn processes (short
        // timeout, cached), so the handler runs on the blocking pool, never
        // an async worker; it is the `agents_routes` read-chain arm, so
        // `cli::dispatch` serves the same body.
        "/cli/agents/cli-status" if !is_post => {
            let params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let r = crate::rt::spawn_blocking(move || {
                crate::cli::dispatch("/cli/agents/cli-status", &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // K2 Connect host-awareness GAP — workspace skill / agent /
        // session / relations / heartbeat-flag / onboarding POST writes.
        // Each wraps the same k2_core fn the renderer's old LOCAL Tauri
        // command called, so the write lands on whichever daemon the
        // renderer is actually talking to (local OR remote). JSON-bodied;
        // method-gated by the `is_post && post_allowed` arm guard + the
        // explicit `require_post` is unnecessary here (the guard IS the
        // gate — a GET on these paths can't match this arm and falls
        // through to the catchall → 404, never a silent mutation).
        // Token-gated like every /cli data route. F5: FS-walk / DB-lock
        // work runs on a blocking thread.
        // 0.39.39 #676 — POST /cli/workspace/set-tab-title. Daemon-
        // canonical tab title write { project, tabId, title }; upserts
        // the `tab_titles` store + broadcasts `TabTitleChanged`. Owner-
        // OR-connect-user auth (token_ok) — a remote connect-user driving
        // a host's tabs is legitimate, same tier as every other /cli data
        // write. Method-gated by this explicit arm (a GET falls through to
        // the catchall → 404, never a silent mutation). DB-lock work runs
        // on a blocking thread (F5).
        p if is_post && post_allowed && p == "/cli/workspace/set-tab-title" => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.20: a login below Admin renames only a tab it may see.
            if let Some(r) = crate::session_origin::tab_title_gate(super::http::extract_token(&query), &body_bytes) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let result = crate::rt::spawn_blocking(move || {
                crate::db_routes::handle_set_tab_title(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // POST /cli/browser/open-url — 0.40.34 browser-open forwarding.
        // Body (form `url=` from the shim's curl --data-urlencode, or
        // JSON `{"url": ...}`): validate http/https-only + length cap,
        // then broadcast the app-level `open_url` session event so every
        // connected app (local or across the K2 Connect tunnel) can open
        // it in a browser tab. NO local open/xdg-open shell-out on this
        // route, ever. token_ok (owner OR connect-user, same tier as the
        // other /cli data writes — low risk: the payload is a validated
        // URL broadcast, no filesystem/exec surface) + require_post per
        // the feedback_post_only_route_guards house rule. Emit is a
        // non-blocking broadcast send, so no spawn_blocking needed.
        p if is_post && post_allowed && p == "/cli/browser/open-url" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let result = crate::browser_routes::handle_open_url(&params, &body_bytes, "shim");
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // POST /cli/browser/notes (+ /redeliver) — Design mode page notes
        // (prd-browser-design-mode-v1 D-A9/D-A10/D-A13). One Thread item
        // with a `design` origin that wakes + injects the pinned Chat like
        // the Thread send button. Auth = a Thread post's: the owner token,
        // a Connect login (plus the #67 remote-instruct opt-in, applied in
        // the handler), or an agent passport on its own workspace
        // (`k2 browser note`). App passes are refused in v1.
        p if is_post
            && post_allowed
            && (p == "/cli/browser/notes" || p == "/cli/browser/notes/redeliver") =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"app passes cannot send design notes"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            // Never trust a query-string stamp: only a validated passport
            // may set the principal below.
            params.remove(crate::caller_workspace::PRINCIPAL_BOUND_KEY);
            let caller = if let Some(ref principal) = scoped_principal {
                if let Some(v) = {
                    let presented = bearer_token
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .or_else(|| super::http::extract_token(&query));
                    presented.and_then(|t| crate::session_token::require_hook(t, p))
                } {
                    params.insert("cell_session_id".to_string(), v.session_id);
                }
                crate::caller_workspace::stamp_principal(&mut params, principal);
                crate::browser_routes::NotesCaller::Agent
            } else if super::http::token_is_owner(&query, state.token.as_str()) {
                crate::browser_routes::NotesCaller::Owner
            } else {
                match super::http::extract_token(&query).and_then(k2_core::connect_users::validate_session) {
                    Some(username) => crate::browser_routes::NotesCaller::ConnectUser(username),
                    None => {
                        super::http::send_response(
                            &mut *stream,
                            "403 Forbidden",
                            "application/json",
                            r#"{"error":"invalid or missing token"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            };
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    if p_owned == "/cli/browser/notes" {
                        crate::browser_routes::handle_notes(&params, &body_bytes, &caller)
                    } else {
                        crate::browser_routes::handle_notes_redeliver(&params, &body_bytes, &caller)
                    }
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // POST /cli/workspace/api-key — B3a (sandbox). Set/clear the
        // PER-WORKSPACE Anthropic API key (BYO key). Body (JSON):
        // `{"project": "<path>", "key": "<api key>"}` (empty `key` clears it).
        // OWNER-ONLY: the key is the workspace's billable credential, so a
        // connect-user session token is rejected (require_owner, not token_ok).
        // POST + body so the secret is never URL-logged. The handler NEVER
        // logs/echoes the key.
        p if is_post && post_allowed && p == "/cli/workspace/api-key" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::rt::spawn_blocking(move || {
                crate::misc_routes::handle_set_workspace_api_key(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Host catalog library create/delete — isolated from the
        // `/cli/context/` token_ok prefix so a Member cannot author
        // packs. require_post + require_manage (owner token or Admin/Owner).
        p if is_post
            && post_allowed
            && (p == "/cli/context/catalog/create" || p == "/cli/context/catalog/delete") =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if super::http::require_manage(&mut *stream, &mut buf, &query, state.token.as_str())
                .await
                .is_none()
            {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::context_routes::dispatch_post(&p_owned, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Context management stack — `/cli/context/*` mutations (add / remove /
        // set-enabled / move / regen). JSON-bodied POSTs; token_ok +
        // require_post. Handlers run in spawn_blocking (SQLite + FS compose).
        // Catalog create/delete are handled above (require_manage).
        p if is_post && post_allowed && p.starts_with("/cli/context/") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::context_routes::dispatch_post(&p_owned, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // POST /cli/workspace/set — 0.40.24 S2 (agent CLI settings plane).
        // Multi-field per-workspace settings write. Body (JSON):
        // `{"project": "<name|path|uuid>", "fields": {"agent_mode": "k2", ...}}`.
        // token_ok (owner or connect-user session, same tier as the other
        // workspace-scoped writes) + require_post per the
        // feedback_post_only_route_guards house rule.
        p if is_post && post_allowed && p == "/cli/workspace/set-handle" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::rt::spawn_blocking(move || {
                crate::workspace_routes::handle_set_handle(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // 0.46.20: the ?project=&enable= switch routes, through the loosening gate.
        p if is_post && post_allowed && crate::agent_access::presence::is_query_door(p) => crate::agent_access::tcp::serve_query_door(&mut *stream, &mut buf, p, &path, &query, bearer_token.as_deref(), state.token.as_str()).await,
        p if is_post && post_allowed && p == "/cli/workspace/set" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.44.4 (noun-tiers A3): agent permission switches need an
            // Admin or Owner login (or the owner token). A Member login may
            // still write every other workspace field. Nothing is applied
            // when refused.
            if let Some(field) =
                crate::workspace_routes::agent_switch_fields_in(&body_bytes).first()
            {
                match super::http::actor_role(&query, state.token.as_str()) {
                    Some(role) if role >= k2_core::connect_users::Role::Admin => {}
                    Some(role) => {
                        let r = crate::workspace_routes::agent_switch_role_required(field, role);
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::cli::CliResponse::forbidden();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            }
            let cred = crate::agent_access::presence::credential_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let result = crate::rt::spawn_blocking(move || {
                crate::agent_access::presence::workspace_set_door(&cred, &body_bytes, || crate::workspace_routes::handle_workspace_set(&body_bytes))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        p if is_post
            && post_allowed
            && (p == "/cli/workspace/resources/add" || p == "/cli/workspace/resources/remove") =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            // Skin add/remove sit in this arm, ahead of any `token_ok`.
            // A `k2skn_` token never reaches `dispatch_post`.
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let mut resources_passport: Option<crate::sidecar_routes::Caller> = None;
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::FILES_WRITE) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::FILES_WRITE,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                // 0.47.0: an agent's (or a K2 shell tab's) passport reaches
                // its OWN workspace's resources (`handle_passport`).
                match crate::sidecar_routes::caller_from_tcp(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                ) {
                    c @ (crate::sidecar_routes::Caller::Agent(_)
                    | crate::sidecar_routes::Caller::Shell { .. }) => {
                        resources_passport = Some(c);
                        None
                    }
                    _ => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        super::http::send_response(
                            &mut *stream,
                            "403 Forbidden",
                            "application/json",
                            r#"{"error":"invalid or missing token"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            super::http::merge_json_object_params(&mut params, &body_bytes);
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || match (skin_pass, resources_passport) {
                (Some(pass), _) if p_owned == "/cli/workspace/resources/add" => {
                    crate::workspace_resources_routes::handle_add_gated(&params, Some(pass))
                }
                (Some(pass), _) if p_owned == "/cli/workspace/resources/remove" => {
                    crate::workspace_resources_routes::handle_remove_gated(&params, Some(pass))
                }
                (Some(_), _) => crate::cli_response::CliResponse::not_found(),
                (None, Some(caller)) => {
                    crate::workspace_resources_routes::handle_passport(&p_owned, true, &params, &caller)
                }
                (None, None) => crate::workspace_resources_routes::dispatch_post(&p_owned, &params),
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(
                &mut *stream,
                result.status,
                result.content_type,
                &result.body,
            )
            .await;
        }
        // POST /cli/agent/retire — 0.40.24 S4 (agent CLI safe
        // decommission). Body (JSON): `{"q": "<name|path|uuid>",
        // "force": bool, "dryRun": bool, "archiveTo": "<dir>"}`.
        // Guards refuse with 409 (CLI exit 3) instead of prompting;
        // success stops the live session, unwires edges, deregisters,
        // cleans non-cascaded rows, and ARCHIVES the folder (never
        // deletes). Admin floor at role_gate (a Member login is refused
        // there); token_ok + require_post per the
        // feedback_post_only_route_guards house rule.
        p if is_post && post_allowed && p == "/cli/agent/retire" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::rt::spawn_blocking(move || {
                crate::agent_retire::handle_agent_retire(&body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Desktop mirrors (0.46.4): the routes this computer's K2 app
        // forwards its former in-process k2-core commands to. This
        // computer only, built like the Home avatar arm: NoLogin policy
        // rows turn every Connect login away at role_gate, and the handler
        // refuses anything but the LOCAL owner token (agent passports, App
        // passes, API keys) with 403 `desktop_local_only`. POST-only (405
        // on GET); capped body (413 + close). Ahead of the connect-gap arm
        // below, whose `/cli/skills/` prefix would otherwise take
        // `/cli/skills/list`.
        p if crate::desktop_mirror_routes::is_route(p) => {
            if !is_post {
                let _ = super::http::require_post(&mut *stream, &mut buf, is_post).await;
                return DispatchOutcome::KeepAlive;
            }
            let body_bytes = match super::http::read_post_body_capped(
                &mut *stream,
                &mut buf,
                crate::desktop_mirror_routes::MAX_BODY,
            )
            .await
            {
                Ok(b) => b,
                Err(refused) => {
                    let r = crate::desktop_mirror_routes::too_large();
                    super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
            };
            let owner = super::http::token_is_owner(&query, state.token.as_str());
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::desktop_mirror_routes::handle(&p_owned, owner, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if is_post
            && post_allowed
            && (p.starts_with("/cli/skills/")
                || p == "/cli/onboarding/set-harness-fanout-enabled"
                || p == "/cli/onboarding/harness-fanout-enabled"
                || p == "/cli/onboarding/set-agents-md-generate-enabled"
                || p == "/cli/onboarding/agents-md-generate-enabled"
                || p == "/cli/canonical/detect-state"
                || p == "/cli/agents/regenerate-workspace-skill"
                || p == "/cli/agents/save-agent-md"
                || p == "/cli/agents/disable-workspace-claude-md"
                || p == "/cli/agents/run-workspace-ingest"
                || p == "/cli/agents/save-session-id"
                || p == "/cli/session/set-surfaced"
                || p == "/cli/heartbeat/set-show-sessions"
                || p == "/cli/relations/create"
                || p == "/cli/relations/delete") =>
        {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // C1: relations create/delete need owner-or-admin OR the
            // agents_can_create_connections toggle (same bar as
            // /cli/connections add|remove).
            let actor_is_privileged =
                super::http::token_is_owner_or_admin(&query, state.token.as_str());
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                dispatch_connect_gap_post(&p_owned, &body_bytes, actor_is_privileged)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Changes tab v1.1 (C5) — review notes writes. Same token gate as
        // the git arm below (owner token or a Connect login; app passes and
        // API keys refused); the author is the credential's actor, never
        // the body. `send` may wake the agent, so it runs on the blocking
        // pool like `workspace/msg`.
        p if is_post && post_allowed && p.starts_with("/cli/git/notes/") => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let actor = super::http::actor_label(&query, state.token.as_str(), None);
            let role = super::http::actor_role(&query, state.token.as_str());
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                let caller = crate::git_notes_routes::human_caller(actor, role);
                crate::git_notes_routes::dispatch_post(
                    &p_owned,
                    &body_bytes,
                    &caller,
                    &crate::git_notes_routes::deliver_to_agent,
                )
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Phase 2 Unit 4 — POST routes for git (the person's git). F5:
        // spawn_blocking because diff/merge/status on large repos
        // can block for 100s of ms.
        p if is_post && post_allowed && p.starts_with("/cli/git/") => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::git_routes::dispatch_unit4_git_post(&p_owned, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // W6 (0.40.30) — agent-preset MUTATIONS are management-plane
        // writes: a preset row decides what command launches, with what
        // env, and which auto-approve flags the host-session strip
        // trusts — so unlike the generic Unit-4 arm below (any authed
        // session), these gate on require_owner_or_admin (#660 tier,
        // same as daemon update). Explicitly POST-gated per
        // feedback_post_only_route_guards (a stray GET here → 405, not
        // the catchall 404). Handlers stay in `dispatch_unit4_post`.
        // Reads (`/cli/presets/list`, `/cli/presets/get`) stay on the
        // generic GET dispatch — any authed session may look.
        "/cli/presets/create" | "/cli/presets/update" | "/cli/presets/delete"
        | "/cli/presets/reorder" | "/cli/presets/reset" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::require_owner_or_admin(&mut *stream, &mut buf, &query, state.token.as_str()).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::db_routes::dispatch_preset_write(&path, &body_bytes, crate::session_origin::opener_of(super::http::extract_token(&query), state.token.as_str()).as_deref());
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Focus-group changes: a passport is classified, so an agent gets `focus_group_needs_person`.
        p if is_post && post_allowed && crate::focus_group_routes::is_change(p) => {
            if crate::focus_group_routes::serve_tcp(&mut *stream, &mut buf, p, &query, bearer_token.as_deref(), state.token.as_str(), ingress.is_tunnel()).await {
                return DispatchOutcome::Done;
            }
        }
        // Phase 2 Unit 4 — POST routes for DB-writing domains. JSON-
        // bodied writes; per-route allowlist + same implicit gate
        // pattern as Unit 6. Dispatch is `dispatch_unit4_post`.
        // (`/cli/presets/*` mutations moved to the owner/admin arm
        // above — W6.)
        p if is_post && post_allowed && (
            p.starts_with("/cli/workspaces/")
                || p.starts_with("/cli/focus-groups/")
                || p.starts_with("/cli/sections/")
                || p.starts_with("/cli/workspace-layouts/")
                || p.starts_with("/cli/timer/")
                || p.starts_with("/cli/window-state/")
                || p.starts_with("/cli/projects/")
        ) => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::db_routes::dispatch_unit4_post(p, &body_bytes);
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // K2 Connect remote-files Phase 2 — POST /cli/fs/upload-binary.
        // Writes an uploaded file's bytes onto the daemon's disk
        // (`<workspace>/.k2so/downloads` for the terminal-drop case).
        //
        // Owner/Connect: token_ok + abs `dir=` (unchanged). Skin: dedicated
        // gated handler (workspace + relative dir; files:write in-room).
        // Do not hang skin off the owner abs-path arm. `post_allowed` +
        // this explicit arm form the method gate (a GET falls through to
        // the catchall → 404).
        // 0.46.9 resumable transfers (`transfer_routes`): an App guest's
        // upload session (create, status, complete, abort, a fresh token)
        // and a file's download token. Small JSON bodies; the bytes go to
        // the token door (`transfer_door`). status is a GET, the rest POST.
        p if crate::transfer_routes::is_upload_route(p) || p == crate::transfer_routes::ROUTE_DOWNLOAD_TOKEN => {
            const TRANSFER_BODY_MAX: usize = 64 * 1024;
            let get_route = p == crate::transfer_routes::ROUTE_STATUS;
            if get_route == is_post || (is_post && !post_allowed) {
                let _ = stream.read(&mut buf).await;
                let r = crate::cli_response::CliResponse::method_not_allowed();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, TRANSFER_BODY_MAX).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::transfer_routes::error_json("413 Payload Too Large", "too_large", "this request carries at most 64 KiB", None);
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let skin_presented = super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token);
            let resp = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass) {
                    None => crate::skin_routes::revoked_skin_response(),
                    Some(pass) => {
                        let download = p == crate::transfer_routes::ROUTE_DOWNLOAD_TOKEN;
                        let admitted = if download {
                            pass.dispatcher_admits_cap(k2_core::skin::CAP_FILES_DOWNLOAD)
                        } else {
                            pass.dispatcher_admits_any(&[crate::skin_routes::FILES_WRITE, k2_core::skin::CAP_FILES_UPLOAD])
                        };
                        if !admitted {
                            crate::skin_routes::missing_cap_response(if download {
                                k2_core::skin::CAP_FILES_DOWNLOAD
                            } else {
                                crate::skin_routes::FILES_WRITE
                            })
                        } else {
                            let p_owned = p.to_string();
                            let query_params = super::http::parse_params(&path, &query);
                            crate::rt::spawn_blocking(move || {
                                let route = p_owned.as_str();
                                if route == crate::transfer_routes::ROUTE_CREATE {
                                    return crate::fs_routes::handle_skin_upload_create(&body_bytes, &pass);
                                }
                                let mut params = if route == crate::transfer_routes::ROUTE_STATUS {
                                    query_params
                                } else {
                                    match crate::transfer_routes::body_params(&body_bytes) {
                                        Ok(m) => m,
                                        Err(r) => return r,
                                    }
                                };
                                if route == crate::transfer_routes::ROUTE_DOWNLOAD_TOKEN {
                                    if let Some(rel) = params.get("relPath").cloned() {
                                        params.entry("path".to_string()).or_insert(rel);
                                    }
                                    return crate::fs_download::handle_token(&params, &pass);
                                }
                                crate::transfer_routes::handle(route, &params, &pass)
                            })
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")))
                        }
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                // A person (the owner token or a Connect login): a download
                // token for a file at its absolute path (the web client's
                // Download and PDF bytes, `fs_download::handle_person_token`).
                // Uploads stay an App guest's.
                if p == crate::transfer_routes::ROUTE_DOWNLOAD_TOKEN {
                    let login = match super::http::extract_token(&query) {
                        Some(t) if super::http::ct_eq_token(t, state.token.as_str()) => "owner".to_string(),
                        Some(t) => k2_core::connect_users::validate_session(t).unwrap_or_default(),
                        None => String::new(),
                    };
                    match crate::transfer_routes::body_params(&body_bytes) {
                        Ok(params) => crate::rt::spawn_blocking(move || crate::fs_download::handle_person_token(&params, &login))
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))),
                        Err(r) => r,
                    }
                } else {
                    crate::transfer_routes::not_a_guest()
                }
            } else {
                crate::cli::CliResponse::forbidden()
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        p if is_post && post_allowed && p == "/cli/fs/upload-binary" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::FILES_WRITE) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::FILES_WRITE,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let resp = crate::rt::spawn_blocking(move || {
                crate::fs_routes::handle_upload_binary_gated(&body_bytes, skin_pass)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // K2 Connect "Clone to" — POST /cli/fs/upload-chunk. Streaming upload
        // for LARGE bundles (GH #3): one ordered chunk per request, appended
        // to a temp `.part` on the daemon's disk and finalized on is_last.
        // Same isolated `token_ok` gate as upload-binary (one-line swap to
        // tighten). Body carries the chunk bytes, never URL-logged.
        //
        // App guests (`k2skn_`): files:write in the named room, jailed
        // room-relative `dir`, part bound to the guest
        // (`fs_routes::handle_skin_upload_chunk`). Every caller's body is
        // read with a cap of one base64 chunk + slack
        // (`fs_guest_upload::MAX_UPLOAD_CHUNK_BODY`): a bigger body can't
        // hold a valid chunk, so it is refused with 413 before it is read.
        p if is_post && post_allowed && p == "/cli/fs/upload-chunk" => {
            const CHUNK_BODY_MAX: usize = k2_core::fs_guest_upload::MAX_UPLOAD_CHUNK_BODY;
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let mut skin_pass = None;
            let refusal = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    None => Some(crate::skin_routes::revoked_skin_response()),
                    Some(pass) if pass.dispatcher_admits_cap(crate::skin_routes::FILES_WRITE) => {
                        skin_pass = Some(pass);
                        None
                    }
                    Some(_) => Some(crate::skin_routes::missing_cap_response(
                        crate::skin_routes::FILES_WRITE,
                    )),
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                Some(crate::cli_response::CliResponse {
                    status: "403 Forbidden",
                    content_type: "application/json",
                    body: r#"{"error":"invalid or missing token"}"#.to_string(),
                })
            };
            if let Some(r) = refusal {
                // Answer, then drain (never buffer) what the client is
                // still sending so it sees the answer, not a reset.
                let unread = super::http::BodyTooLarge { declared: None, read: 0, remaining: None };
                super::http::refuse_body_too_large(
                    &mut *stream,
                    &unread,
                    r.status,
                    r.content_type,
                    &r.body,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body_capped(&mut *stream, &mut buf, CHUNK_BODY_MAX).await;
            let body_bytes = match body {
                Ok(b) => b,
                Err(refused) => {
                    let msg = serde_json::json!({
                        "error": "too_large",
                        "message": format!(
                            "one upload-chunk request carries at most {} bytes of base64 ({} MiB decoded); send smaller chunks",
                            CHUNK_BODY_MAX,
                            k2_core::fs_commands::MAX_UPLOAD_CHUNK_SIZE / (1024 * 1024)
                        ),
                    })
                    .to_string();
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        &msg,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            if let Some(pass) = skin_pass {
                let resp = crate::rt::spawn_blocking(move || {
                    crate::fs_routes::handle_upload_chunk_gated(&body_bytes, Some(pass))
                })
                .await
                .unwrap_or_else(|e| {
                    crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
                });
                super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                    .await;
            } else {
                let result = crate::fs_routes::handle_upload_chunk(&body_bytes);
                super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                    .await;
            }
        }
        // 0.40.22 — POST /cli/fs/compress + /cli/fs/compress-cancel.
        // Server-side folder → zip as an async job (worker thread streams
        // the archive; `GET /cli/fs/compress-status` polls it). Matched on
        // path ALONE (no is_post guard) so a stray GET hits require_post's
        // explicit 405 per feedback_post_only_route_guards. Same isolated
        // `token_ok` gate as upload-binary (one-line swap to tighten).
        p if p == "/cli/fs/compress" || p == "/cli/fs/compress-cancel" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = if p == "/cli/fs/compress" {
                crate::fs_routes::handle_compress(&body_bytes)
            } else {
                crate::fs_routes::handle_compress_cancel(&body_bytes)
            };
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // POST /cli/fs/extract + /cli/fs/extract-cancel — server-side zip
        // → folder (inverse of compress). Same require_post + token_ok
        // gate; `GET /cli/fs/extract-status` polls via misc_routes.
        p if p == "/cli/fs/extract" || p == "/cli/fs/extract-cancel" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = if p == "/cli/fs/extract" {
                crate::fs_routes::handle_extract(&body_bytes)
            } else {
                crate::fs_routes::handle_extract_cancel(&body_bytes)
            };
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // 0.40.22 "Clone to this computer" — POST /cli/clone/pack +
        // /cli/clone/pack-cleanup. Pull-pack as an async job (worker thread
        // builds the bundle; `GET /cli/clone/pack-status` polls it;
        // `cleanup` reclaims the bundle after the client's download).
        // Matched on path ALONE (no is_post guard) so a stray GET hits
        // require_post's explicit 405 per feedback_post_only_route_guards.
        // Same isolated `token_ok` gate as the clone bundle/unpack arm.
        // 0.40.22 pull-pack status poll (was a plain misc GET). Own arm so
        // the clone gate runs on it like every other clone door (CL4).
        "/cli/clone/pack-status" => {
            let _ = stream.read(&mut buf).await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let clone_who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            if let Err(r) = crate::clone_gate::check(&clone_who, crate::clone_gate::Door::PackStatus, ingress.as_str()) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            let result = crate::clone_routes::handle_clone_pack_status(&params);
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body).await;
        }
        // POST /cli/clone/preview — the names-only plan for the Clone dialog
        // and `k2 clone preview` (prd-clone-carries-threads-and-vault-v1
        // CL25). Clone gate first; the inventory walk runs off the loop.
        p if p == "/cli/clone/preview" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Clone gate (prd-clone-carries-threads-and-vault-v1 §7.6): the
            // owner, or a login with "Can clone" (+ the master switch for
            // the personal-computer doors). Agents propose instead.
            let clone_who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            if let Err(r) = crate::clone_gate::check(
                &clone_who,
                crate::clone_gate::Door::for_path(p).unwrap_or(crate::clone_gate::Door::Bundle),
                ingress.as_str(),
            ) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let vault_caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str()).ok();
            let r = crate::rt::spawn_blocking(move || crate::clone_preview::handle(&clone_who, vault_caller.as_ref(), &body_bytes))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Thread export / import / imports (prd-clone-carries-threads-and-
        // vault-v1 T4). Ahead of the shared `/cli/thread/` arms. Export and
        // import are clone doors (gate first); the handler narrows them to
        // Owner/Admin people.
        p if crate::thread_transfer_routes::is_route(p) => {
            if crate::thread_transfer_routes::is_post_route(p)
                && !super::http::require_post(&mut *stream, &mut buf, is_post).await
            {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::thread_transfer_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::vault_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let clone_who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            if let Some(door) = crate::clone_gate::Door::for_path(p) {
                if let Err(r) = crate::clone_gate::check(&clone_who, door, ingress.as_str()) {
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            }
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                let home = k2_core::paths::home_dir().unwrap_or_default();
                crate::thread_transfer_routes::handle(&p_owned, &clone_who, &body_bytes, &params, &home)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // prd-k2-db-rename-v1: K2's own database (`k2 db home`). GET is the
        // owner or an Admin; POST keep is the owner only (DB-A6). The
        // handler classifies the caller.
        p if crate::db_home_routes::is_route(p) => {
            if p == "/cli/db-home/keep" && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if is_post {
                // The choice rides the query; drain any body. One too big
                // to drain is refused and the socket closed: its unread
                // rest must never be read as the next request.
                if let Err(refused) = super::http::read_post_body_capped(&mut *stream, &mut buf, 4096).await {
                    super::http::refuse_body_too_large(
                        &mut *stream,
                        &refused,
                        "413 Payload Too Large",
                        "application/json",
                        r#"{"error":"this route takes no body (the choice rides the query)","code":"too_large"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            } else {
                // Consume the peeked GET head, or the keep-alive loop
                // answers it again on this socket.
                let _ = stream.read(&mut buf).await;
            }
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::db_home_routes::handle(&p_owned, is_post, &who, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Agent clone proposals (prd-clone-carries-threads-and-vault-v1
        // §4.4, CL21): outside `/cli/clone/` so a passport can propose,
        // list and withdraw its own; approve/deny/finish are people only
        // (the handler classifies the caller; approve runs the clone gate).
        p if crate::clone_proposal_routes::is_route(p) => {
            if crate::clone_proposal_routes::is_post_route(p)
                && !super::http::require_post(&mut *stream, &mut buf, is_post).await
            {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::clone_proposal_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::clone_proposal_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let ingress_s = ingress.as_str().to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::clone_proposal_routes::handle(&p_owned, who, &body_bytes, &params, &ingress_s)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if p == "/cli/clone/pack" || p == "/cli/clone/pack-cleanup" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Clone gate (prd-clone-carries-threads-and-vault-v1 §7.6): the
            // owner, or a login with "Can clone" (+ the master switch for
            // the personal-computer doors). Agents propose instead.
            let clone_who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            if let Err(r) = crate::clone_gate::check(
                &clone_who,
                crate::clone_gate::Door::for_path(p).unwrap_or(crate::clone_gate::Door::Bundle),
                ingress.as_str(),
            ) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // Who asked, in vault terms: a pack may seal the workspace's
            // vault secrets for the owner's own move (clone_vault).
            let vault_caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str()).ok();
            let result = if p == "/cli/clone/pack" {
                crate::clone_routes::handle_clone_pack(&body_bytes, vault_caller)
            } else {
                crate::clone_routes::handle_clone_pack_cleanup(&body_bytes)
            };
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // Clone carries vault secrets (prd-clone-carries-threads-and-vault-v1
        // §6, slice A): POST /cli/clone/vault/{plan,confirm,export,import,copy}.
        // People only: agent passports never reach `/cli/clone/` (the deny
        // prefix in session_token); the handler refuses a passport again and
        // narrows copy/confirm to Owner/Admin. Matched on path alone so a
        // stray GET gets require_post's 405.
        p if crate::clone_vault::is_route(p) => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::clone_vault::MAX_BODY).await {
                Ok(b) => b,
                Err(_) => {
                    let r = crate::vault_routes::too_large();
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            };
            // Clone gate first (CL4): the vault half of a clone is a clone door.
            let clone_who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            if let Err(r) = crate::clone_gate::check(
                &clone_who,
                crate::clone_gate::Door::for_path(p).unwrap_or(crate::clone_gate::Door::Bundle),
                ingress.as_str(),
            ) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            let r = crate::rt::spawn_blocking(move || crate::clone_vault::handle(&p_owned, caller, &body_bytes, &ingress_label))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // K2 Connect "Clone to" P2 — POST /cli/clone/bundle + /cli/clone/unpack.
        //
        // `bundle` (SOURCE side) builds the scrubbed tar.gz + captures the
        // source workspace's K2 settings; `unpack` (DESTINATION side)
        // extracts at recomputed paths, registers the folder as a project,
        // and applies the manifest settings.
        //
        // SANDBOX/AUTH DECISION: gated by `token_ok` (any authed user —
        // owner token OR a connect-user session), same isolated-gate
        // pattern as `fs/upload-binary`. Split into its own arm AHEAD of the
        // shared `/cli/fs/` POST arm so tightening to `require_manage` later
        // is a one-line swap here with no effect on the fs routes.
        p if is_post && post_allowed
            && (p == "/cli/clone/bundle" || p == "/cli/clone/unpack") =>
        {
            // ── isolated clone auth gate (swap this one line) ──
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Clone gate (prd-clone-carries-threads-and-vault-v1 §7.6): the
            // owner, or a login with "Can clone" (+ the master switch for
            // the personal-computer doors). Agents propose instead.
            let clone_who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            if let Err(r) = crate::clone_gate::check(
                &clone_who,
                crate::clone_gate::Door::for_path(p).unwrap_or(crate::clone_gate::Door::Bundle),
                ingress.as_str(),
            ) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // Who asked, in vault terms: bundle may seal and unpack may add
            // the workspace's vault secrets on the owner's own move.
            let vault_caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str()).ok();
            let result = if p == "/cli/clone/bundle" {
                crate::clone_routes::handle_clone_bundle(&body_bytes, vault_caller)
            } else {
                crate::clone_routes::handle_clone_unpack(&body_bytes, vault_caller, &clone_who, ingress.as_str())
            };
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // Skin create/copy/move/rename — dedicated gated arms BEFORE the
        // unit6 abs-path catchall (`token_ok` never accepts `k2skn_`).
        // Owner/Connect abs path= unchanged. Rename stays `{old_path, new_name}`
        // on the owner branch.
        p if is_post
            && post_allowed
            && (p == "/cli/fs/create" || p == "/cli/fs/copy" || p == "/cli/fs/move"
                || p == "/cli/fs/rename") =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::FILES_WRITE) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::FILES_WRITE,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let path_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || match path_owned.as_str() {
                "/cli/fs/create" => crate::fs_routes::handle_create_gated(&body_bytes, skin_pass),
                "/cli/fs/copy" => crate::fs_routes::handle_copy_gated(&body_bytes, skin_pass),
                "/cli/fs/move" => crate::fs_routes::handle_move_gated(&body_bytes, skin_pass),
                "/cli/fs/rename" => crate::fs_routes::handle_rename_gated(&body_bytes, skin_pass),
                _ => crate::cli_response::CliResponse::not_found(),
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Zen Mode v1 (prd-zen-mode-v1 Z15, vs-live Z59): `/cli/zen/*` is
        // this computer's `~/.k2/zen`. POST rows refuse a GET with 405
        // (require_post); every arm consumes its request before answering
        // (keep-alive ratchet); bodies over 64 KB get 413 and close. Only
        // the LOCAL owner token passes: a Connect login of any role, an app
        // pass or an agent passport gets 403 `zen_local_only` (Z15a).
        // k2 sidecar v1 (prd-k2-sidecar-cli-v1 §5.1): new / list / stop
        // and the agent-access switch. POST rows refuse a GET with 405
        // (require_post; also refused centrally). Bodies go through the
        // capped reader: over the cap → 413 and the socket closes, so the
        // unread rest is never parsed as the next request (SC42). Every
        // refusal consumes the request first. Auth lives in the handler:
        // owner token, a Connect login (floors in route_policy), or a
        // passport whose VALIDATED session decides agent vs shell (SC36).
        // LLM login wallet. POST rows are POST-only (require_post); bodies
        // go through the capped reader (over the cap → 413, socket closes).
        // Auth in the handler: owner token / Connect login = full; a
        // passport (agent OR K2 shell tab) = read-only.
        // Root helper (prd-k2-root-helper-v1 §8.3): status is a Member read
        // (agents too, is_agent_verb); update/rollback are POST-only Admin
        // steps the handler refuses for any passport. Capped bodies.
        p if crate::root_helper_routes::is_route(p) => {
            let post_row = crate::root_helper_routes::is_post_route(p);
            if post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(
                    &mut *stream,
                    &mut buf,
                    crate::root_helper_routes::MAX_BODY,
                )
                .await
                {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::root_helper_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::sidecar_routes::caller_from_tcp(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::root_helper_routes::handle(&p_owned, caller, &body_bytes, &params)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Sew chat passes (S28 §9, K7) and the owner handoff mint (S32
        // §11.1, person-confirmed). POST-only; loopback/LAN only; the pass
        // route reads ONLY `Authorization: Bearer` (never `?token=` or a
        // cookie, which the folded `query` would carry) and refuses browser
        // headers. Responses are `Cache-Control: no-store`.
        p if crate::chat_pass::mint::is_route(p) => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes =
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::chat_pass::mint::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::chat_pass::routes::error(413, "body_too_large", "chat-pass bodies are at most 4 KiB", None);
                        super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, "Cache-Control: no-store\r\n").await;
                        return DispatchOutcome::Done;
                    }
                };
            let ingress_label = ingress.as_str().to_string();
            let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
            let reply = if p == crate::chat_pass::mint::PASS {
                let browser = crate::chat_pass::mint::has_browser_headers(&headers_blob);
                let bearer = bearer_token.clone();
                let owner = state.token.as_str().to_string();
                // K-M4: the App link this arrived on (task-local; read it
                // before the blocking hop).
                let link = crate::apps::gateway::current();
                crate::rt::spawn_blocking(move || {
                    crate::chat_pass::mint::handle_pass(&crate::chat_pass::mint::PassRequest {
                        ingress: &ingress_label,
                        ip: &ip,
                        browser,
                        bearer: bearer.as_deref(),
                        owner_token: &owner,
                        body: &body_bytes,
                        link: link.as_deref().map(|l| crate::chat_pass::mint::OnLink {
                            app_id: &l.app_id,
                            service_id: &l.service_id,
                            link_id: &l.link_id,
                        }),
                    })
                })
                .await
            } else {
                let caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
                crate::rt::spawn_blocking(move || {
                    crate::chat_pass::mint::handle_owner_handoff(&ingress_label, caller, &body_bytes)
                })
                .await
            };
            let reply = reply.unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")).into());
            let mut extra = String::from("Cache-Control: no-store\r\n");
            if let Some(secs) = reply.retry_after_secs {
                extra.push_str(&format!("Retry-After: {secs}\r\n"));
            }
            let r = reply.response;
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, &extra).await;
        }
        // Sew chat-pass keys (S28 §10, K6): Owner/Admin people, loopback/
        // LAN only; the emergency wipe needs a vault confirm. POST-only rows
        // 405 on GET; bodies are capped; no key material in any response.
        p if crate::chat_pass::routes::is_route(p) => {
            let post_row = crate::chat_pass::routes::is_post_route(p);
            if post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::chat_pass::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::chat_pass::routes::error(413, "body_too_large", "chat-key bodies are at most 4 KiB", None);
                        super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, "Cache-Control: no-store\r\n").await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::chat_pass::routes::handle(&p_owned, is_post, &ingress_label, caller, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, "Cache-Control: no-store\r\n").await;
        }
        // K2 vault (prd-k2-vault-v1 §15, KV14): one module arm. POST-only
        // rows 405 on GET; bodies are capped; the handler maps the caller.
        p if crate::vault_routes::is_route(p) => {
            let post_row = crate::vault_routes::is_post_route(p);
            if post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::vault_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::vault_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let peer = crate::vault::actor::tcp_peer(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::vault::request_peer::scoped(peer, || crate::vault_routes::handle(&p_owned, caller, &body_bytes, &params, &ingress_label))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // `k2 job` (prd-vault-gaps-v1 item 5): POST-only rows 405 on GET;
        // bodies are capped; the handler maps the caller (owner/Admin
        // people, a workspace's own agent; never a job's own passport).
        p if crate::jobs::routes::is_route(p) => {
            let post_row = crate::jobs::routes::is_post_route(p);
            if post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::jobs::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::jobs::routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::vault::actor::from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::jobs::routes::handle(&p_owned, caller, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // App users' personal wallets, the owner's side (0.46.3): the
        // owner token and Admin+ logins; an agent of an App's workspace with
        // switch 2 may set its fallback. No route returns a secret.
        p if crate::person_wallet_routes::is_owner_route(p) => {
            let get_ok = crate::person_wallet_routes::OWNER_GET.contains(&p);
            if !get_ok && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::person_wallet_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::person_wallet_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::sidecar_routes::caller_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::person_wallet_routes::handle_owner(&p_owned, caller, is_post, &body_bytes, &params, &ingress_label)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Mobile dev (prd-mobile-dev-v1, 0.46.6): `/cli/sim/*` for the
        // owner, logins (role floors in route_policy), shell tabs and agent
        // passports on their own workspace with the switch on. App passes
        // and API keys are `wrong_credential` in the handler. The stream
        // socket has its own arm.
        p if crate::sim_routes::is_route(p) => {
            if crate::sim_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::sim_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::sim_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::sidecar_routes::caller_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::sim_routes::handle(&p_owned, caller, is_post, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if crate::llm_accounts_routes::is_route(p) => {
            let post_row = crate::llm_accounts_routes::is_post_route(p);
            if post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(
                    &mut *stream,
                    &mut buf,
                    crate::llm_accounts_routes::MAX_BODY,
                )
                .await
                {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::llm_accounts_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::sidecar_routes::caller_from_tcp(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::llm_accounts_routes::handle(&p_owned, caller, &body_bytes, &params, &ingress_label)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // prd-custom-app-push-v1 (0.46.4): `k2 app push …` for the owner,
        // Admins and the App's agent. Caller rules live in the handler.
        p if crate::app_push::owner_routes::is_route(p) => {
            if crate::app_push::owner_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::app_push::owner_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::app_push::owner_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::app_push::owner_routes::handle(&p_owned, who, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Email Notifications (prd-email-notifications-core-v1, 0.46.5):
        // `k2 notifications email …` (owner/Admins) and `k2 app email …`
        // (owner, Admins, the App's agent). Caller rules live in the
        // handlers; every mutation is POST-only.
        // Off (K2_EMAIL_NOTIFICATIONS=off), these fall through to the unknown-route
        // answer, as before the feature (security review L9).
        p if crate::email_notify::box_enabled()
            && (crate::email_notify::owner_routes::is_route(p)
                || crate::email_notify::app_routes::is_route(p)
                || crate::email_notify::agent_notices::is_agent_route(p)) =>
        {
            let post_route = crate::email_notify::owner_routes::is_post_route(p)
                || crate::email_notify::app_routes::is_post_route(p)
                || crate::email_notify::agent_notices::is_agent_route(p);
            if post_route && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::email_notify::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::email_notify::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                if crate::email_notify::owner_routes::is_route(&p_owned) {
                    crate::email_notify::owner_routes::handle(&p_owned, who, is_post, &body_bytes, &params)
                } else if crate::email_notify::agent_notices::is_agent_route(&p_owned) {
                    crate::email_notify::agent_notices::handle(&p_owned, who, is_post, &body_bytes)
                } else {
                    crate::email_notify::app_routes::handle(&p_owned, who, is_post, &body_bytes, &params)
                }
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // RS-A15 (0.46.1): the owner's per-App grants and guest rooms over
        // the CLI. Not behind the preview flag (every published service).
        // Caller rules live in the handler.
        p if crate::apps::guest_rooms::ROUTES.contains(&p) => {
            if crate::apps::guest_rooms::POST_ROUTES.contains(&p)
                && !super::http::require_post(&mut *stream, &mut buf, is_post).await
            {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::apps::grace::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::apps::grace::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::apps::guest_rooms::handle(&p_owned, &who, is_post, &body_bytes, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.46.0 App grace (the cross-over plan): warnings, clean mode,
        // App keys, held requests. Not behind the preview flag: they serve
        // every published --cmd service. Caller rules live in the handler.
        p if crate::apps::grace::is_route(p) => {
            if crate::apps::grace::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::apps::grace::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::apps::grace::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::apps::grace::handle(&p_owned, who, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // app-user-profile (0.46.5): an App's profile settings. The owner,
        // an Admin, or the App's own agent with "manage its Apps' users"
        // (lower only, its own workspace's Apps; checked in the handler).
        crate::app_profile_routes::SETTINGS => {
            let body = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let r = crate::rt::spawn_blocking(move || crate::app_profile_routes::handle_settings(&who, is_post, &body, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Room-scope R9/R16 (0.46.1): `k2 app members|self|usage|room-names`.
        // Not behind the runtime switch: room members include the box
        // login's guests. Passport rules live in the handler.
        p if crate::apps::surfaces::is_route(p) => {
            if crate::apps::surfaces::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::apps::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::apps::routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::apps::surfaces::handle(&p_owned, who, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.46.7 (prd-tauri-core-0467-v1 TC-17): what this server can do
        // for Apps. A read for any credential but an App pass; a passport
        // sees its own workspace's Apps and compute nodes. Answers while
        // Apps are off (that is one of its rows).
        p if p == crate::capabilities::ROUTE => {
            let _ = stream.read(&mut buf).await;
            if is_post {
                let r = crate::cli_response::CliResponse::method_not_allowed();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let r = crate::rt::spawn_blocking(move || crate::capabilities::handle(who, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.46.17: `k2 explain <kit id>`, the Markdown kit's page (`crate::kit_explain_route::serve_tcp`).
        p if p == crate::kit_explain_route::ROUTE => if crate::kit_explain_route::serve_tcp(&mut *stream, &mut buf, is_post, &path, &query, bearer_token.as_deref(), state.token.as_str()).await { return DispatchOutcome::Done; },
        // SOC 2 report card: `/cli/compliance/*` (B-4) and `/cli/agent-principal/set` (B-7), one arm (`crate::compliance_routes::dispatch`; auth, role filter and the purge's confirm live in the handlers).
        p if crate::compliance_routes::is_dispatched(p) => if crate::compliance_routes::dispatch(&mut *stream, &mut buf, is_post, p, &query, bearer_token.as_deref(), state.token.as_str()).await { return DispatchOutcome::Done; },
        // Agent Isolation M2 B4: `k2 agent isolation layout on|off|status` (`crate::agent_isolation_layout::serve_tcp`).
        p if p == crate::agent_isolation_layout::ROUTE => if crate::agent_isolation_layout::serve_tcp(&mut *stream, &mut buf, is_post, &path, &query, bearer_token.as_deref(), state.token.as_str()).await { return DispatchOutcome::Done; },
        // Agent Isolation kernel checks: `k2 agent isolation kernel on|off|status` (`crate::agent_isolation_kernel::serve_tcp`).
        p if p == crate::agent_isolation_kernel::ROUTE => if crate::agent_isolation_kernel::serve_tcp(&mut *stream, &mut buf, is_post, &path, &query, bearer_token.as_deref(), state.token.as_str()).await { return DispatchOutcome::Done; },
        // K5 Admin Agent (prd-k5-admin-agent-v3 §6.1): the people's
        // switches and list. Switched off in this build: every route
        // refuses first (`crate::admin_agent::gate`).
        p if crate::admin_agent::routes::is_route(p) => {
            crate::admin_agent::routes::serve_tcp(&mut *stream, &mut buf, is_post, &path, &query, bearer_token.as_deref(), state.token.as_str(), ingress).await;
            return DispatchOutcome::Done;
        }
        // App runtime stage 1 (prd-k2-app-runtime-v1 §8.5). Dark (404) until
        // Apps (beta) (`apps`, default on) or K2_APPS is on. Passport rules live in the handler.
        p if crate::apps::routes::is_route(p) => {
            if !k2_core::deploy::enabled() {
                let _ = stream.read(&mut buf).await;
                let r = crate::apps::routes::dark();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // S28 `k2 app shell`: a WebSocket. The handler checks the caller
            // and the App before the upgrade.
            if p == crate::apps::exec::SHELL_PATH {
                let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
                let params = super::http::parse_params(&path, &query);
                let access = crate::apps::exec::ShellAccess::new(&query, bearer_token.as_deref(), state.token.as_str());
                crate::apps::exec::serve_shell(&mut *stream, who, params, access).await;
                return DispatchOutcome::Done;
            }
            if crate::apps::routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                // `k2 app exec` carries its stdin (0.46.11): a larger cap.
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::apps::routes::max_body(p)).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::apps::routes::too_large_for(p);
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::apps::routes::handle(&p_owned, who, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // K2 compute nodes (prd-k2-compute-nodes-v1). Dark (404) until
        // K2_COMPUTE / computePreview is on (CN30). The two sockets carry no
        // HTTP credential: `Public` rows whose handlers fail closed on the
        // signed handshake / one-time code (CN11, CN19).
        // Postal (Beta, prd-postal-in-k2-v1): `postal_routes::serve_tcp` reads, guards and answers.
        p if crate::postal_routes::is_route(p) => if !crate::postal_routes::serve_tcp(&mut *stream, &mut buf, p, &path, &query, is_post, bearer_token.as_deref(), state.token.as_str()).await { return DispatchOutcome::Done; },
        // Agent hire (prd-agent-hire-templates-v1 "build A", 0.45.6): the
        // recipe door, teardown, team links, the hire root and the
        // `k2 msg who` sender check. Floors live in route_policy; the
        // handler classifies the caller (owner, login, passport) itself.
        p if crate::hire_routes::is_route(p) => {
            if crate::hire_routes::is_post_route(p)
                && !super::http::require_post(&mut *stream, &mut buf, is_post).await
            {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::hire_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::hire_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let idem = super::http::extract_header(&headers_blob, "Idempotency-Key").map(str::to_string);
            let p_owned = p.to_string();
            let phone = crate::agent_access::phone_of(crate::agent_access::presented(&query, bearer_token.as_deref()));
            let r = crate::rt::spawn_blocking(move || {
                crate::agent_access::presence::with_answer_phone(phone, || crate::hire_routes::handle_cli(&p_owned, who, is_post, &body_bytes, &params, idem.as_deref()))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Usage v2 (prd-usage-v2): ledger report, activity log, limits.
        // The handler classifies the caller (Owner/Admin full, a passport
        // its own workspace, Members refused).
        p if crate::usage_routes::is_route(p) => {
            if crate::usage_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::usage_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::cli_response::CliResponse::bad_request("body too large");
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::usage_routes::handle(&p_owned, &who, is_post, &body_bytes, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // People and channels on Home (prd-home-people-channels-v1 S3): the
        // family answers itself (dark, POST guards, the person check, WS).
        p if crate::home_chat::routes::is_route(p) => {
            crate::home_chat::serve(&mut *stream, &mut buf, p, &path, &query, is_post, bearer_token.as_deref(), state.token.as_str(), &headers_blob).await;
            return DispatchOutcome::Done;
        }
        // WS /cli/voice/events (prd-voice-chat-only-members-v1 §6.3): only
        // `voice_rooms_changed`. Any live login (a Voice & Chat only one
        // included, the VoiceChat row) or the owner token; dark like the
        // rest of the family.
        p if p == crate::voice::events_ws::PATH => {
            if !k2_core::voice_preview::enabled() {
                let _ = stream.read(&mut buf).await;
                let r = crate::voice::routes::dark();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let token = super::http::extract_token(&query).unwrap_or_default().to_string();
            // H2 / L9: at most MAX_PER_LOGIN of these sockets per Voice &
            // Chat only login; every other login and the owner token open
            // as many as their windows need.
            let _slot = match k2_core::connect_users::validate_session_role(&token) {
                Some((login, role)) => match crate::voice::events_ws::slot_for(&login, role) {
                    Ok(s) => s,
                    Err(()) => {
                        let _ = stream.read(&mut buf).await;
                        super::http::send_response(
                            &mut *stream,
                            "429 Too Many Requests",
                            "application/json",
                            r#"{"ok":false,"error":{"code":"too_many_sockets","hint":"at most 3 voice event sockets per Voice & Chat only login"}}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                },
                None => None,
            };
            crate::voice::events_ws::serve(stream, token, state.token.to_string()).await;
            return DispatchOutcome::Done;
        }
        // 0.46.11: agents review the K5 rooms' transcripts (the switch "Read
        // call transcripts", the read log, the per-room notes). Dark with the
        // rest of the family; the handler classifies every caller.
        p if crate::voice::transcripts::is_route(p) => {
            if !k2_core::voice_preview::enabled() {
                let _ = stream.read(&mut buf).await;
                let r = crate::voice::routes::dark();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if crate::voice::transcripts::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::voice::transcripts::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::voice::routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let r = crate::voice::transcripts::handle(p, &who, is_post, &params, &body_bytes).await;
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Voice rooms (preview, prd-k2-voice-rooms-v1 §9.1, lane C): dark
        // (404 voice_rooms_off) while voice_rooms_preview is off. Floors for
        // logins live in route_policy; the handler classifies every caller.
        // A held join waits up to 20 s on the blocking pool (M11).
        p if crate::voice::routes::is_route(p) => {
            // DM calls answer while Home chat is on, preview or not (the
            // handler then takes only a DM call).
            if !k2_core::voice_preview::enabled() && !(k2_core::home_chat::enabled() && crate::voice::routes::dm_capable(p)) {
                let _ = stream.read(&mut buf).await;
                let r = crate::voice::routes::dark();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if crate::voice::routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::voice::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::voice::routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::voice::routes::Caller::from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let owner = state.token.to_string();
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::voice::routes::handle(&p_owned, caller, &owner, is_post, &body_bytes))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Sew on K2 (S29 K12): the Sew server on this box. Floors live in
        // route_policy; the handler classifies the caller (owner, login,
        // passport + "Manage Sew") and runs person-only steps on a vault
        // confirm.
        p if crate::sew::routes::is_route(p) => {
            if crate::sew::routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::sew::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::sew::routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::sew::routes::handle(&p_owned, who, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Signed approvals (prd-signed-approvals-v1 S1): the whole arm is approve/tcp.rs.
        p if crate::agent_access::tcp::is_route(p) => crate::agent_access::tcp::serve(&mut *stream, &mut buf, is_post, p, &query, bearer_token.as_deref(), state.token.as_str()).await,
        p if crate::approve::routes::is_route(p) => crate::approve::tcp::serve(&mut *stream, &mut buf, is_post, p, &path, &query, bearer_token.as_deref(), state.token.as_str()).await,
        // The card answer record (prd-permission-card-tiers-v1 §7.5): people only, live whatever the admin switch says.
        p if crate::cards_routes::is_route(p) => crate::cards_routes::serve(&mut *stream, &mut buf, is_post, p, &path, &query, bearer_token.as_deref(), state.token.as_str()).await,
        // Permission cards (prd-agent-settings-cards-v1 rev 3.1 §2.4, lane
        // A1). Skipped while the server switch is off, so the family
        // answers exactly as an unknown route does today. With it on, the
        // handler gives an agent whose own switch is off today's body for
        // its method, and checks the method itself (POST verbs → 405).
        p if crate::permission::routes::is_route(p) && k2_core::permission::gate::server_on() => {
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::permission::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::permission::routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::permission::routes::handle(
                    &p_owned,
                    who,
                    is_post,
                    &body_bytes,
                    &params,
                    crate::permission::routes::Transport::Tcp,
                )
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if crate::compute_routes::is_route(p) => {
            if !k2_core::compute::enabled() {
                let _ = stream.read(&mut buf).await;
                let r = crate::compute_routes::dark();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if crate::compute_routes::is_socket(p) {
                crate::compute_routes::serve_socket(p, stream, ingress).await;
                return DispatchOutcome::Done;
            }
            if crate::compute_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::compute_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::compute_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            // "Allow managing compute nodes" only for passports on the
            // loopback listener (never LAN, tunnel, App link or a proxy).
            let local = ingress == Ingress::Loopback;
            let phone = crate::agent_access::phone_of(crate::agent_access::presented(&query, bearer_token.as_deref()));
            let r = crate::rt::spawn_blocking(move || crate::agent_access::presence::with_answer_phone(phone, || crate::compute_routes::handle_from(&p_owned, who, &body_bytes, &params, local)))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Sew chat S30 (`k2 chat` + the chat approval queue). The handler
        // classifies the caller (passport-only chat verbs; person or
        // Manage-Sew deciders on approvals); 503 until Sew is installed.
        p if crate::sew_chat::routes::is_route(p) => {
            if crate::sew_chat::routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::sew_chat::routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::sew_chat::routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::sew_chat::routes::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::sew_chat::routes::handle(&p_owned, who, &body_bytes, &params, is_post)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Garden v3 data sources (contract-sources-v1 §4). Always on; the
        // handler classifies the caller (app passes 403, no credential 401).
        p if crate::sources_routes::is_route(p) => {
            if crate::sources_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::sources_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::sources_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::sources_routes::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::sources_routes::handle(&p_owned, who, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Settings → Tickets (0.45.4). GET: any login or the owner token
        // (canEdit says whether the caller may change them). POST:
        // Owner/Admin floor in route_policy; the handler also refuses an
        // agent passport (an agent never loosens its own rules).
        crate::ticket_settings_routes::PATH => {
            if is_post {
                let body_bytes = match super::http::read_post_body_capped(
                    &mut *stream,
                    &mut buf,
                    crate::ticket_settings_routes::MAX_BODY_BYTES,
                )
                .await
                {
                    Ok(b) => b,
                    Err(refused) => {
                        let hint = serde_json::json!({
                            "ok": false,
                            "error": { "code": "body_too_large", "hint": "the body is at most 16 KiB" },
                        })
                        .to_string();
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            &hint,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                };
                let writer = crate::ticket_settings_routes::writer_from_tcp(
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                let ingress_label = ingress.as_str().to_string();
                let r = crate::rt::spawn_blocking(move || {
                    let (r, outcome) = crate::ticket_settings_routes::handle_post(&body_bytes, &writer);
                    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                        "tickets-settings",
                        &writer.audit_user(),
                        outcome,
                        ingress_label,
                        "-",
                        "cli",
                    ));
                    r
                })
                .await
                .unwrap_or_else(|e| {
                    crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
                });
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            } else {
                let _ = stream.read(&mut buf).await;
                if !super::http::token_ok(&query, state.token.as_str()) {
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        r#"{"error":"invalid or missing token"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
                let can_edit =
                    super::http::token_is_owner_or_admin(&query, state.token.as_str());
                let r = crate::rt::spawn_blocking(move || {
                    crate::ticket_settings_routes::handle_get(can_edit)
                })
                .await
                .unwrap_or_else(|e| {
                    crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
                });
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            }
        }
        // `k2 sessions` (prd-workspace-sessions-cli-v1 §5): roster, past,
        // show, open. Classified like `k2 sidecar` (the handler's caller
        // rules); open is POST-only with the capped reader (413 closes).
        p if crate::workspace_sessions_routes::is_route(p) => {
            let post_row = crate::workspace_sessions_routes::is_post_route(p);
            if post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(
                    &mut *stream,
                    &mut buf,
                    crate::workspace_sessions_routes::body_cap(p),
                )
                .await
                {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::workspace_sessions_routes::too_large(p);
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::sidecar_routes::caller_from_tcp(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::workspace_sessions_routes::handle(&p_owned, caller, &body_bytes, &params, &ingress_label)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Plan 4b v6: Claude's bypass-permissions question accepted for one
        // workspace. The state is GET; accept and ask-again are POST-only
        // (require_post). Capped bodies (over the cap → 413, the socket
        // closes). Auth in the handler: the owner token or a Connect login
        // (floors in route_policy, the role checked again); a passport, app
        // pass or API key is `wrong_credential`.
        p if crate::bypass_consent_routes::is_route(p) => {
            if crate::bypass_consent_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::bypass_consent_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            r#"{"error":{"code":"body_too_large","hint":"bypass-consent bodies are at most 4 KiB"}}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::sidecar_routes::caller_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            let r = tokio::task::spawn_blocking(move || {
                crate::bypass_consent_routes::handle(is_post, &p_owned, &caller, &body_bytes, &params, &ingress_label)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if crate::sidecar_routes::is_route(p) => {
            let post_row = crate::sidecar_routes::is_post_route(p);
            if post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(
                    &mut *stream,
                    &mut buf,
                    crate::sidecar_routes::body_cap(p),
                )
                .await
                {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::sidecar_routes::too_large(p);
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let caller = crate::sidecar_routes::caller_from_tcp(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let ingress_label = ingress.as_str().to_string();
            // agent-access-write-v1: `/set` knows a paired phone from a desktop.
            let phone = (p == crate::agent_access::SET).then(|| crate::agent_access::phone_of(crate::agent_access::presented(&query, bearer_token.as_deref()))).flatten();
            let r = crate::rt::spawn_blocking(move || {
                if p_owned == crate::agent_access::SET {
                    return crate::agent_access::set_route(caller, phone, &body_bytes, &ingress_label);
                }
                crate::sidecar_routes::handle(&p_owned, caller, &body_bytes, &params, &ingress_label)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Voice & Chat only shares (prd-voice-chat-only-members-v1, the
        // reviewer extension): `/cli/shared*`. VoiceChat policy rows; the
        // handler answers only a live voice_chat login and builds every
        // inner Thread request itself (shared_routes module doc).
        p if crate::shared_routes::is_route(p) => {
            if crate::shared_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::shared_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::shared_routes::refuse("413 Payload Too Large", "too_large", "request bodies here are at most 64 KiB");
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let login = crate::shared_routes::login_of(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::shared_routes::handle(&p_owned, login.as_deref(), &params, &body_bytes))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Gardens on the phone (prd-gardens-on-phone-v1 §3): the remote
        // Garden door, ahead of the generic Zen arm. Member policy rows let
        // every credential through role_gate; the handler's one gate takes
        // the owner token or a paired phone of the owner person. An ended
        // device session got 403 device_session_ended before any arm.
        p if crate::zen_remote_routes::is_route(p) => {
            if crate::zen_remote_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::zen_remote_routes::max_body(p)).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::zen_remote_routes::refuse(
                            "413 Payload Too Large",
                            "too_large",
                            format!("request bodies here are at most {} KiB", crate::zen_remote_routes::max_body(p) / 1024),
                        );
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::zen_remote_routes::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::zen_remote_routes::handle(&p_owned, &who, &params, &body_bytes))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Garden data (contract-garden-data-v1 §4.1): the widget door
        // `/cli/zen/call` and the agent/person door `/cli/zen/data/*`, ahead
        // of the generic Zen arm. NoLogin rows already turned Connect logins
        // away at role_gate; the handler classifies everyone else.
        p if crate::zen_data_routes::is_route(p) => {
            if crate::zen_data_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::zen_data_routes::max_body(p)).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::zen_data_routes::too_large(p);
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::zen_data_routes::who_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let head = headers_blob.clone();
            let r = crate::rt::spawn_blocking(move || {
                crate::zen_data_routes::handle(&p_owned, who, &body_bytes, &params, &head)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Garden access (prd-garden-access-v1 G14): the list, the ask and
        // History, only with the `gardenAccess` switch on (off, these paths
        // fall to the Zen arm's 404 as at 0.46.3). GET and POST share
        // `/cli/zen/garden/access`, so the method goes to the handler.
        p if crate::zen_access_routes::is_route(p) && k2_core::zen::garden_access::enabled() => {
            if crate::zen_access_routes::POST_ONLY.contains(&p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::zen_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::zen_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let owner = super::http::token_is_owner(&query, state.token.as_str());
            let caller = crate::zen_routes::zen_caller(p, &query, bearer_token.as_deref(), state.token.as_str());
            let ingress_label = ingress.as_str().to_string();
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::zen_access_routes::handle(&p_owned, is_post, owner, &caller, &ingress_label, &params, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if p.starts_with("/cli/zen/") => {
            let is_post_row = crate::zen_routes::POST_ROUTES.contains(&p);
            if is_post_row && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::zen_routes::max_body(p)).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::zen_routes::too_large_for(p);
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let owner = super::http::token_is_owner(&query, state.token.as_str());
            // Zen v2 (UWB3): who presented what, for the owner-only routes
            // and their audit line; Garden Lock tells a session passport
            // (an agent or a K2 terminal) apart from other credentials.
            let caller = crate::zen_routes::zen_caller(p, &query, bearer_token.as_deref(), state.token.as_str());
            let ingress_label = ingress.as_str().to_string();
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::zen_routes::handle(&p_owned, owner, &caller, &ingress_label, &params, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Home avatar cache (prd-home-picker-and-remote-avatars-v1 P18, vs-live
        // P34): `~/.k2/cache/agent-avatars/`, this computer only, built like
        // Zen's arm. POST rows refuse a GET with 405; every arm consumes its
        // request before answering (keep-alive); an oversized body gets 413
        // and closes. NoLogin policy rows turn every Connect login away at
        // role_gate; the handler refuses anything but the owner token.
        // Local Grok Bots (0.45.7): read + send for Grok Bot agents on this
        // computer. Humans only (owner token / Connect login); the handler
        // refuses passports, App passes and API keys. POST-only rows 405 a
        // GET; every branch consumes its request (keep-alive).
        p if crate::grokbots_routes::is_route(p) => {
            if crate::grokbots_routes::is_post_only(p) && !is_post {
                let _ = super::http::require_post(&mut *stream, &mut buf, is_post).await;
                return DispatchOutcome::KeepAlive;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::grokbots_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::grokbots_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::grokbots_routes::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::grokbots_routes::handle(&p_owned, is_post, who, &body_bytes, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Send feedback to K2 (prd-k2-product-feedback-v1 PF17, 0.46.11):
        // never under `/cli/feedback/` (the tickets' POST prefix arm). People
        // (owner token, Connect logins at the Member floor) and passports;
        // the handler refuses App passes and API keys. POST-only rows 405 a
        // GET; every branch consumes its request (keep-alive). The
        // screenshot upload takes a 3 MiB body, every other route 1 MiB
        // (`max_body`), refused before it is buffered.
        p if crate::product_feedback_routes::is_route(p) => {
            if crate::product_feedback_routes::is_post_only(p) && !is_post {
                let _ = super::http::require_post(&mut *stream, &mut buf, is_post).await;
                return DispatchOutcome::KeepAlive;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::product_feedback_routes::max_body(p)).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::product_feedback_routes::too_large(p);
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::product_feedback_routes::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::product_feedback_routes::handle(&p_owned, is_post, who, &body_bytes, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Link previews (prd-link-previews-v1 §4.1): people only (owner
        // token, Connect logins at the Member floor); the handler refuses
        // passports and App passes. POST-only: a GET is 405 and consumed
        // (keep-alive). The body is at most 8 KiB, refused before it is
        // buffered. A 429 carries Retry-After.
        p if crate::link_preview::routes::is_route(p) => {
            if !is_post {
                let _ = super::http::require_post(&mut *stream, &mut buf, is_post).await;
                return DispatchOutcome::KeepAlive;
            }
            let body_bytes = match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::link_preview::routes::MAX_BODY).await {
                Ok(b) => b,
                Err(refused) => {
                    let r = crate::link_preview::routes::too_large();
                    super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let a = crate::rt::spawn_blocking(move || crate::link_preview::routes::handle_fetch(true, who, &body_bytes))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")).into());
            match a.retry_after {
                Some(secs) => {
                    super::http::send_response_with_headers(&mut *stream, a.resp.status, a.resp.content_type, &a.resp.body, &format!("Retry-After: {secs}\r\n")).await
                }
                None => super::http::send_response(&mut *stream, a.resp.status, a.resp.content_type, &a.resp.body).await,
            }
        }
        p if crate::home_avatar_routes::is_route(p) => {
            let is_post_row = crate::home_avatar_routes::POST_ROUTES.contains(&p);
            if is_post_row && !is_post {
                // Only GET reaches here (the method allowlist 405s the rest),
                // and a GET has no body: require_post consumed the whole
                // request, so the socket stays good for the next one.
                let _ = super::http::require_post(&mut *stream, &mut buf, is_post).await;
                return DispatchOutcome::KeepAlive;
            }
            let body_bytes = if is_post {
                let cap = crate::home_avatar_routes::max_body(p);
                match super::http::read_post_body_capped(&mut *stream, &mut buf, cap).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::home_avatar_routes::too_large(p);
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let owner = super::http::token_is_owner(&query, state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::home_avatar_routes::handle(&p_owned, owner, &params, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Phase 2 Unit 6 — POST routes for filesystem / chat /
        // themes / skill-layers / review-checklist. All JSON-bodied;
        // delegate to per-domain modules. The match-arm guard
        // (`is_post && post_allowed && starts_with`) is the implicit
        // method gate — a GET on these paths falls through to the
        // generic `/cli/` catchall below, which returns a 404
        // "unknown route" since dispatch doesn't have GET handlers
        // for these paths. Functionally equivalent to Unit 5/7a's
        // explicit 405s; the response code differs but no silent
        // mutation is possible either way.
        p if is_post && post_allowed && p == "/cli/fs/write-file" => {
            // Skin files write: dedicated arm before the host-wide `/cli/fs/`
            // catch. Owner/Connect unchanged (no workspace= required).
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::FILES_WRITE) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::FILES_WRITE,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let resp = crate::rt::spawn_blocking(move || {
                crate::fs_routes::handle_write_file_gated(&body_bytes, skin_pass)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Plus-menu sandbox. Owner token only — ahead of the `/cli/sandbox/`
        // prefix, which is `token_ok` (a connect-user must not create a cell).
        p if is_post && post_allowed && p == "/cli/sandbox/open" => {
            if !super::http::token_is_owner(&query, state.token.as_str()) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::sandbox_chat_routes::handle_sandbox_open(&body_bytes);
            super::http::send_response(
                &mut *stream,
                result.status,
                result.content_type,
                &result.body,
            )
            .await;
        }
        // App parity (0.46.3): an App guest / App pass asks which paths in
        // a room's messages it may open (its own file rights only).
        p if is_post
            && post_allowed
            && p == "/cli/fs/resolve-links"
            && super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) =>
        {
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass) {
                None => crate::skin_routes::revoked_skin_response(),
                Some(pass) => crate::rt::spawn_blocking(move || {
                    crate::fs_routes::handle_resolve_links_guest(&body_bytes, &pass)
                })
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))),
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if is_post && post_allowed && (
            p.starts_with("/cli/fs/")
                || p.starts_with("/cli/chat/")
                || p.starts_with("/cli/sandbox/")
                || p.starts_with("/cli/themes/")
                || p.starts_with("/cli/skill-layers/")
                || p.starts_with("/cli/review-checklist/")
        ) => {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let result = crate::read_routes::with_read_login(if p == "/cli/fs/resolve-links" { read_person_login(&query, bearer_token.as_deref(), state.token.as_str()) } else { None }, || dispatch_unit6_post(p, &body_bytes, &crate::sandbox_chat_routes::ReopenCaller::of(&query, state.token.as_str())));
            super::http::send_response(&mut *stream, result.status, "application/json", &result.body)
                .await;
        }
        // Phase 2.1 — workspace inbox POST routes. Query-string only
        // (no body). Token gate is explicit per method-gate rule;
        // body is drained to keep the connection clean. Filesystem
        // operations run in spawn_blocking per F5 (atomic-rename of
        // a `.md` file isn't slow, but `safe_delete::trash` calls
        // into macOS Finder via AppleScript and CAN block).
        // Feedback F1 — `/cli/feedback/*` mutations (create / comment /
        // answer / resolve). JSON-bodied POSTs; token_ok (owner OR
        // connect-user session — connect users see + answer feedback,
        // PRD §4.3) + require_post per feedback_post_only_route_guards.
        // Handlers run in spawn_blocking (SQLite writes).
        // thread-read-v1 (0.46.1): a PERSON's unread counts, read cursors
        // and mutes (`read_routes`). Owner token → "owner", a live Connect
        // session → its username; anything else (agent passports, app
        // passes, API keys) is 403: agents have no read state. A GET on
        // the POST-only routes was answered 405 above, before auth.
        p if crate::read_routes::is_read_route(p) => {
            let login = read_person_login(&query, bearer_token.as_deref(), state.token.as_str());
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            // App parity (0.46.3): an App guest or App pass reads and marks
            // its OWN cursors in its rooms' Threads (`handle_guest`).
            let skin_token = super::http::extract_token(&query)
                .filter(|t| k2_core::skin::is_skin_token(t))
                .map(str::to_string);
            if login.is_none() {
                if let Some(tok) = skin_token {
                    let r = match crate::apps::gateway::resolve_pass(&tok) {
                        // A′ fence (app-mobile-access-v1): a live pass on a
                        // read route with no catalog `app` row (e.g.
                        // project-group/read) gets exactly what it got
                        // unfenced: `handle_guest` answers it not_a_person.
                        None if crate::routes::pass_gate::fenced() => crate::read_routes::not_a_person(),
                        None => crate::skin_routes::revoked_skin_response(),
                        Some(pass) => {
                            let params = super::http::parse_params(&path, &query);
                            let p_owned = p.to_string();
                            crate::rt::spawn_blocking(move || {
                                crate::overlay_routes::with_request_skin(Some(pass.clone()), || {
                                    crate::read_routes::handle_guest(is_post, &p_owned, &params, &body_bytes, &pass)
                                })
                            })
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
                            })
                        }
                    };
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            }
            let Some(login) = login else {
                let r = crate::read_routes::not_a_person();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::read_routes::handle(is_post, &p_owned, &params, &body_bytes, &login)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        // Folder trust (prd-security-sweep-0464-v1 SS10): `status` (GET or
        // POST, any login or an agent passport), `request` (agents ask: it
        // only presents the card), `decide` / `reset` (the owner: the
        // handler runs `require_action_card_person`; a passport never gets
        // this far, they aren't agent verbs). The POST-only ones answered a
        // GET with 405 above, before auth.
        p if p.starts_with("/cli/folder-trust/") => {
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let mut params = super::http::parse_params(&path, &query);
            // 0.46.4 stamp-strip: identity keys come from the token only.
            crate::caller_workspace::strip_request_stamps(&mut params);
            if let Some(v) = {
                let presented = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| super::http::extract_token(&query));
                presented.and_then(|t| crate::session_token::require_hook(t, p))
            } {
                params.insert("cell_session_id".to_string(), v.session_id);
            }
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let session_author = crate::session_author::for_request(&query, state.token.as_str(), "agent");
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::folder_trust::dispatch(is_post, &p_owned, &params, &body_bytes, &session_author)
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        p if is_post && post_allowed && p.starts_with("/cli/thread/") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
            } else {
                None
            };
            let mut bound_skin = None;
            // `/cli/thread/message/delete` is not a pass route yet: it has no
            // catalog row, so an App pass is refused here the same way the
            // A′ fence refuses it (fence on or off, one answer). Guests
            // deleting their own posts over HTTP comes with its catalog row.
            let skin_thread_write = matches!(
                p,
                "/cli/thread/post" | "/cli/thread/answer" | "/cli/thread/void"
            );
            let (auth_ok, scoped_principal, skin_author) = if skin_presented {
                match skin_pass {
                    // A′: a live pass fenced off a route with no catalog row
                    // gets the answer it always got here.
                    None if super::pass_gate::fenced() => {
                        let _ = stream.read(&mut buf).await;
                        super::http::send_response(
                            &mut *stream,
                            "403 Forbidden",
                            "application/json",
                            r#"{"error":"skin tokens cannot use this room"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if skin_thread_write
                            && pass.dispatcher_admits_any(&[crate::skin_routes::THREAD_POST, crate::skin_routes::TICKETS_POST]) =>
                    {
                        let name = pass.username.clone();
                        bound_skin = Some(pass);
                        (true, None, Some(name))
                    }
                    // inbox-catchup-v1 (0.46.3): a guest catches up on its
                    // own rooms with its Thread read rights (the handler
                    // resolves and checks each entry like `GET /cli/thread`).
                    Some(pass)
                        if p == crate::overlay_routes::catchup::ROUTE
                            && pass.dispatcher_admits_cap(crate::skin_routes::THREAD_READ) =>
                    {
                        bound_skin = Some(pass);
                        (true, None, None)
                    }
                    // 0.46.9: an attachment's download token, with the
                    // attachment door's own Thread read rights (the handler
                    // adds the guest's file rights and files:download).
                    Some(pass)
                        if p == crate::transfer_routes::ROUTE_ATTACHMENT_TOKEN
                            && pass.dispatcher_admits_cap(crate::skin_routes::THREAD_READ) =>
                    {
                        bound_skin = Some(pass);
                        (true, None, None)
                    }
                    Some(_) if p == crate::transfer_routes::ROUTE_ATTACHMENT_TOKEN => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::thread_attachments::cap_refused(crate::skin_routes::THREAD_READ);
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                    Some(_) if p == crate::overlay_routes::catchup::ROUTE => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::THREAD_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(_) if skin_thread_write => {
                        let _ = stream.read(&mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::THREAD_POST,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(_) => {
                        let _ = stream.read(&mut buf).await;
                        super::http::send_response(
                            &mut *stream,
                            "403 Forbidden",
                            "application/json",
                            r#"{"error":"skin tokens cannot use this room"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let (ok, scoped) = token_or_scoped_hook_auth(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                (ok, scoped, None)
            };
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            // 0.46.4 stamp-strip: identity keys come from the token only
            // (a Member's `principal_bound=1&project_id=…&from=owner` posted
            // as "owner"); `dispatch_post_as` keeps body values out too.
            crate::caller_workspace::strip_request_stamps(&mut params);
            if let Some(v) = {
                let presented = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| super::http::extract_token(&query));
                presented.and_then(|t| crate::session_token::require_hook(t, p))
            } {
                params.insert("cell_session_id".to_string(), v.session_id);
            }
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let p_owned = p.to_string();
            let session_author = if let Some(name) = skin_author {
                name
            } else {
                crate::session_author::for_request(&query, state.token.as_str(), crate::session_author::OWNER_TOKEN)
            };
            // inbox-catchup-v1: `gb:` entries go through the Grok Bots
            // gate as the TCP caller (never for an App guest), project chat
            // entries through the project chat read's member rules, and one
            // catch-up runs per presented token at a time (C2).
            let catchup_ctx = (p == crate::overlay_routes::catchup::ROUTE).then(|| {
                let who = bound_skin.is_none().then(|| {
                    crate::grokbots_routes::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str())
                });
                let caller = crate::sidecar_routes::caller_from_tcp(
                    crate::project_group_routes::MESSAGES_PATH,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                let key = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| super::http::extract_token(&query))
                    .map(|t| format!("tok:{t}"));
                (who, key, caller)
            });
            // Permission cards: the answer's ingress, for the actions that
            // keep Settings' loopback/LAN-only rule (sew.owner-handoff).
            let answer_ingress = ingress.as_str();
            // The card answer record: how the answering login signed in.
            let presented_token = crate::card_audit::presented_token(bearer_token.as_deref(), &query);
            // A paired phone answering: its loosening takes a signed approval.
            let answer_phone = crate::agent_access::phone_of(crate::agent_access::presented(&query, bearer_token.as_deref()));
            let resp = crate::rt::spawn_blocking(move || {
                crate::card_audit::with_presented_token(presented_token.as_deref(), || crate::agent_access::presence::with_answer_phone(answer_phone, || crate::permission::answer::with_ingress(answer_ingress, || crate::overlay_routes::with_request_skin(bound_skin, || {
                    crate::caller_workspace::with_request_principal(scoped_principal, || match catchup_ctx {
                        Some((who, key, caller)) => crate::overlay_routes::catchup::handle(
                            &params,
                            &body_bytes,
                            who.as_ref(),
                            key.as_deref(),
                            Some(&caller),
                        ),
                        None => crate::overlay_routes::dispatch_post_as(
                            &p_owned,
                            &params,
                            &body_bytes,
                            &session_author,
                        ),
                    })
                }))))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Skin tickets POST — dedicated exact arms before the host-wide
        // `/cli/feedback/` glob. waiting-count stays off this door. assign
        // joined in 0.43.3 (prd-app-tickets-websocket-v1): an app pass
        // needs tickets:post in the ticket's room.
        p if is_post
            && post_allowed
            && matches!(
                p,
                "/cli/feedback/create"
                    | "/cli/feedback/comment"
                    | "/cli/feedback/answer"
                    | "/cli/feedback/resolve"
                    | "/cli/feedback/assign"
            ) =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::TICKETS_POST) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::TICKETS_POST,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            // Ticket brief H29: the door is decided HERE, from the token
            // that authenticated, never from body fields or from the
            // `session_author` string (its `unwrap_or_else("owner")`
            // fallback would label an odd Connect session as an agent).
            let door = if skin_pass.is_some() {
                crate::feedback_routes::CreateDoor::App
            } else if super::http::token_is_owner(&query, state.token.as_str()) {
                crate::feedback_routes::CreateDoor::Owner
            } else {
                crate::feedback_routes::CreateDoor::Connect
            };
            // Ticket brief H30: `create` may carry a 1 MiB brief; refuse a
            // larger body BEFORE buffering it. 413 + close (Done): the
            // unread rest must never be parsed as the next request.
            let body_bytes = if p == "/cli/feedback/create" {
                match super::http::read_post_body_capped(
                    &mut *stream,
                    &mut buf,
                    k2_core::feedback_brief::MAX_CREATE_BODY_BYTES,
                )
                .await
                {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::feedback_routes::create_body_too_large(refused.declared);
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                            .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                super::http::read_post_body(&mut *stream, &mut buf).await
            };
            let p_owned = p.to_string();
            let session_author = if let Some(ref pass) = skin_pass {
                pass.username.clone()
            } else {
                crate::session_author::for_request(&query, state.token.as_str(), crate::session_author::OWNER_TOKEN)
            };
            let ticket_actor = crate::first_run_routes::ticket_actor(&query, state.token.as_str(), skin_pass.is_some());
            let result = crate::rt::spawn_blocking(move || {
                crate::first_run_routes::feedback_post(&p_owned, &body_bytes, &session_author, skin_pass, door, ticket_actor.as_ref())
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        p if is_post && post_allowed && p.starts_with("/cli/feedback/") => {
            // Ticket brief H29: `create` is claimed by the exact arm above
            // (same `is_post && post_allowed` guard), which decides the
            // door. This glob must never see it.
            debug_assert_ne!(p, "/cli/feedback/create", "create belongs to the exact arm");
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let session_author = crate::session_author::for_request(&query, state.token.as_str(), crate::session_author::OWNER_TOKEN);
            let result = crate::rt::spawn_blocking(move || {
                crate::feedback_routes::dispatch_post_as(&p_owned, &body_bytes, &session_author)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // DNS K1 — `/cli/dns/*` mutations. JSON-bodied POSTs;
        // token_ok OR scoped require_hook (same dual-auth as mail).
        // Handlers run in spawn_blocking (blocking reqwest to the web
        // DNS API + SQLite toggle reads). Principal stamped for scoped
        // callers; zone create/delete are owner-only local rejects.
        p if is_post && post_allowed && p.starts_with("/cli/dns/") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::dns_routes::dispatch_post(&p_owned, &body_bytes)
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Custom domains — cert issue/renew + hostname add/remove are
        // dual-auth (owner or dns_manage scoped). Apex attach/remove
        // stay owner-only below. GET list is the dual-auth arm later.
        p if is_post
            && post_allowed
            && (p == "/cli/certs/issue"
                || p == "/cli/certs/renew"
                || p == "/cli/domains/names"
                || p == "/cli/domains/names/remove") =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                let r = auth_scope_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            // People need Admin (0.46.20; the table rows say the same); an
            // agent's passport goes on to the handler's dns_manage gate.
            if scoped_principal.is_none() {
                if let Some(r) = login_below_admin(&query, state.token.as_str()) {
                    let _ = stream.read(&mut buf).await;
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::domain_routes::dispatch_post(&p_owned, &body_bytes)
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        p if is_post
            && post_allowed
            && (p == "/cli/domains"
                || p == "/cli/domains/remove"
                || p == "/cli/domains/refresh"
                || p == "/cli/certs/upload"
                || p == "/cli/certs/config") =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                let r = auth_scope_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::domain_routes::dispatch_post(&p_owned, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // K2 Mail — `/cli/mail/*` mutations. JSON-bodied POSTs;
        // token_ok + require_post per feedback_post_only_route_guards.
        // OWNER-OR-ADMIN additionally gates the server/domain/config/
        // approvals paths (PRD §10: server lifecycle + domains + mode/
        // relay config + approvals are owner surface; address
        // create/delete + send/reply stay workspace-token so agents
        // can act — their own gating is the mail_agent_send mode +
        // cap, enforced handler-side). Handlers run in spawn_blocking
        // (SQLite writes + blocking Stalwart dials; S5's send/reply
        // `--wait` holds the request up to 900 s).
        // Outside forwards (prd-hostmail-external-forwarding-v1 §3.3,
        // 0.46.7): `/cli/mail/self/forward*` is a mailbox's own PERSON. The
        // person comes from the token (owner token → `owner`; a live Connect
        // session → its person key), never the body; agent passports, app
        // passes and API keys fail `validate_session` → 403. The handler
        // acts only on a mailbox linked to that person. Ahead of the
        // `/cli/mail/*` arms so a passport never reaches it.
        p if crate::mail::forward::is_self_route(p) => {
            let actor = if super::http::token_is_owner(&query, state.token.as_str()) {
                Some(crate::notify_routes::Actor::owner_token())
            } else {
                super::http::extract_token(&query)
                    .filter(|t| !t.is_empty())
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|u| crate::notify_routes::Actor::login(&u))
            };
            let person = actor.as_ref().and_then(|a| {
                let people = k2_core::notify_prefs::People::load().ok()?;
                crate::notify_routes::actor_person(&people, a)
            });
            let Some(person) = person else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    concat!(r#"{"ok":false,"error":{"code":"person_only","hint":"this is a person's own mailbox route (Settings, or "#, cli_name!(), r#" mail forward as a box login); agents use "#, cli_name!(), r#" hostmail forward with mail-manage on"}}"#),
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let p_owned = p.to_string();
            let params = super::http::parse_params(p, &query);
            let result = crate::rt::spawn_blocking(move || {
                crate::mail::forward::self_route(is_post, &p_owned, &body_bytes, &person, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // The mail reader (prd-ocmail-admin-in-k2-v1 OA1–OA9): a person's
        // tool, ahead of every other mail arm. The owner token or a Connect
        // login only; an agent passport gets 403 owner_only before anything
        // else (the cell socket answers the same, and the reader is never
        // in `cli::dispatch`). Every inbox it reaches is decided and logged
        // in `mailbox_guard` (Rule::Reader) before the engine is dialled.
        p if crate::mail::routes_reader::is_reader_path(p) => {
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let r = if !super::http::token_ok(&query, state.token.as_str()) {
                let presented = presented_bearer(&query, bearer_token.as_deref());
                if !presented.is_empty() && crate::session_token::validate_hook(presented).is_some() {
                    crate::mail::routes_reader::agent_refusal()
                } else {
                    crate::cli_response::CliResponse::forbidden()
                }
            } else {
                let viewer = mail_viewer(&query, state.token.as_str(), None);
                let params = super::http::parse_params(&path, &query);
                let message_ref = if is_post {
                    serde_json::from_slice::<serde_json::Value>(&body_bytes)
                        .ok()
                        .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
                } else {
                    params.get("id").cloned()
                };
                let ip_hint = mail_ip_hint(ingress, stream);
                let p_owned = p.to_string();
                crate::rt::spawn_blocking(move || {
                    crate::mail::mailbox_guard::run(viewer, &p_owned, message_ref, Some(ip_hint.as_str()), || {
                        crate::mail::routes_reader::dispatch(&p_owned, is_post, &params, &body_bytes)
                    })
                })
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")))
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.44.4: `/cli/mail/attachments` POST (the `out=` write form) goes
        // to the params arm below, not the JSON-body POST table.
        p if is_post && post_allowed && p.starts_with("/cli/mail/") && p != "/cli/mail/attachments" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                // #34: valid scoped passport on owner surface → owner_only
                // (exit 3), not opaque "invalid or missing token".
                let _ = stream.read(&mut buf).await;
                let r = mail_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            if let Err(r) = crate::mail_routes::mail_manage_authorized(
                p,
                super::http::token_is_owner_or_admin(&query, state.token.as_str()),
                scoped_principal.as_ref(),
            ) {
                // #34: M5 flag-off / M6 / Member → owner_only (exit 3).
                // Read (and note) the whole body: the permission-card
                // wrapper reads it (0.46.8: `k2 mail sending <ws> …` names
                // its card from `workspace` and `agentSend`).
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let daemon_port = state.port;
            // OA0: a login or the owner token naming a workspace is held to
            // the person-mailbox rule and logged (agents: unchanged).
            let viewer = mail_viewer(&query, state.token.as_str(), scoped_principal.as_ref());
            let message_ref = serde_json::from_slice::<serde_json::Value>(&body_bytes)
                .ok()
                .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string));
            let ip_hint = mail_ip_hint(ingress, stream);
            let cred = crate::agent_access::presence::credential_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let result = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::mail::mailbox_guard::run(viewer, &p_owned, message_ref, Some(ip_hint.as_str()), || {
                        // 0.46.20: "Let this agent send email" on is a loosening.
                        crate::agent_access::presence::mail_config_door(&cred, &p_owned, &body_bytes, || {
                            crate::mail_routes::dispatch_post_at(&p_owned, &body_bytes, Some(daemon_port))
                        })
                    })
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Guest stamped SQL. Exact path, before the `/cli/db/` skin 404
        // glob. GET is 405 here; the top guard already 405s HEAD/PUT.
        // `k2 db upgrade` (0.46.3 S5): its own arm so the caller is
        // classified like the compute routes (owner token, login, passport)
        // and "local" is the loopback listener; the handler's
        // versions_access gate decides (§12). POST mutates; GET reads.
        p if p == "/cli/db/upgrade" => {
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            // A passport over TCP is never "local" here (review #2 F10): a
            // proxy on the box can forward to the loopback listener. Agents
            // move their databases over their cell socket; the owner token
            // and logins don't depend on it.
            let _ = ingress;
            let who = crate::sql::pgmove::k2::classify(&who, false);
            let params = super::http::parse_params(&path, &query);
            let r = crate::rt::spawn_blocking(move || crate::sql::pgmove::k2::handle(who, is_post, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Named Postgres clusters (0.46.11, prd-named-pg-clusters-v1): the
        // caller is classified like `k2 db upgrade` (a TCP passport is never
        // local; agents act over their cell socket), and the handler's
        // versions_access gate decides.
        p if p == "/cli/db/clusters" => {
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let who = crate::sql::pgmove::k2::classify(&who, false);
            let params = super::http::parse_params(&path, &query);
            let r = crate::rt::spawn_blocking(move || {
                crate::sql::named_routes::handle(crate::sql::routes::current_ops(), who, is_post, &body_bytes, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // `k2 db cluster archive <name> on|off` (0.46.17): POST only; the
        // same caller classification and gate as `cluster restart`.
        p if p == "/cli/db/clusters/archive" => {
            if !is_post {
                let _ = stream.read(&mut buf).await;
                let r = crate::cli_response::CliResponse::method_not_allowed();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let who = crate::sql::pgmove::k2::classify(&who, false);
            let r = crate::rt::spawn_blocking(move || {
                crate::sql::named_routes::handle_archive(crate::sql::routes::current_ops(), who, is_post, &body_bytes)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if p == "/cli/db/query" => {
            if !is_post {
                let _ = stream.read(&mut buf).await;
                let r = crate::cli_response::CliResponse::method_not_allowed();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass) if pass.session => Some(pass),
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::platform_store_forbidden();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let (auth_ok, _) = token_or_scoped_hook_auth(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                if !auth_ok {
                    let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let r = sql_dual_auth_failure(p, &query, bearer_token.as_deref());
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let r = crate::cli_response::CliResponse {
                    status: "403 Forbidden",
                    content_type: "application/json",
                    body: r#"{"error":"session token required"}"#.to_string(),
                };
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            };
            let Some(pass) = skin_pass else {
                return DispatchOutcome::Done;
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let resp = crate::rt::spawn_blocking(move || {
                crate::sql::routes::handle_db_query(&body_bytes, Some(pass))
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Dump-table writes — exact paths before the skin 404 glob so
        // store PUT/create/rm/drop stay 404 for skin. Never starts_with
        // `/cli/db/rows`.
        p if is_post
            && post_allowed
            && (p == "/cli/db/rows"
                || p == "/cli/db/rows/update"
                || p == "/cli/db/rows/delete") =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let mut scoped_principal = None;
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass) if !pass.session => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::platform_store_forbidden();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::STORE_WRITE) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::STORE_WRITE,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let (auth_ok, principal) = token_or_scoped_hook_auth(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                if !auth_ok {
                    let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let r = sql_dual_auth_failure(p, &query, bearer_token.as_deref());
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
                scoped_principal = principal;
                None
            };
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    match p_owned.as_str() {
                        "/cli/db/rows/update" => {
                            crate::sql::routes::handle_dump_update_gated(&body_bytes, skin_pass)
                        }
                        "/cli/db/rows/delete" => {
                            crate::sql::routes::handle_dump_delete_gated(&body_bytes, skin_pass)
                        }
                        _ => crate::sql::routes::handle_dump_insert_gated(&body_bytes, skin_pass),
                    }
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Skin cannot mutate store/db. Dedicated arm before the owner glob.
        p if is_post
            && post_allowed
            && (p.starts_with("/cli/db/") || p.starts_with("/cli/store/"))
            && super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::cli_response::CliResponse::not_found();
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                .await;
        }
        // Workspace data sidecar — `/cli/db/*` + `/cli/store/*` mutations.
        p if is_post
            && post_allowed
            && (p.starts_with("/cli/db/") || p.starts_with("/cli/store/")) =>
        {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                let r = sql_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            if crate::sql_routes::is_owner_level_mutation(p)
                && !super::http::token_is_owner_or_admin(&query, state.token.as_str())
            {
                let _ = stream.read(&mut buf).await;
                let r = crate::sql_routes::owner_only_response();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            if let Some(r) = crate::sql_routes::post_refusal(
                p, &body_bytes, &query, state.token.as_str(), scoped_principal.is_some(),
            ) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let p_owned = p.to_string();
            let manages = super::http::token_is_owner_or_admin(&query, state.token.as_str());
            let cred = crate::agent_access::presence::credential_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let result = crate::rt::spawn_blocking(move || {
                // A database create's access raise takes the person's confirm first.
                crate::agent_access::presence::sql_post_door(&cred, &p_owned, &body_bytes, || crate::sql_routes::dispatch_post_as(&p_owned, &body_bytes, scoped_principal, manages))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Projects V1 P2 — `/cli/project-group/*` mutations (create /
        // rename / delete / pin / sort / add-member / remove-member /
        // set-poc / msg / set-icon / set-color / set-default-view /
        // dashboard/save-layout /
        // dashboard/rename / dashboard/create / dashboard/delete /
        // dashboard/reorder).
        // JSON-bodied POSTs; token_ok (owner OR connect-user session —
        // connect users see projects too, PRD §4.1) + require_post per
        // feedback_post_only_route_guards. Project chat post (`msg`) is
        // open to every login (the Viewer role it once refused is gone —
        // prd-remove-viewer-role-v1.md). The `dashboard/*` mutations
        // — and the §6.7.7 `set-icon`/`set-color` appearance mutations
        // — are additionally owner-or-admin-gated (PRD §6.3 resolved
        // Q2: owners and admins create/rearrange/save; members see but
        // cannot change). Handlers run in
        // spawn_blocking (SQLite writes + the PoC injection's wake path
        // can block). Session author for chat attribution is resolved
        // HERE from the token (owner → "owner", connect-user → username)
        // and passed into the handler — never trusted from the body for
        // human posts (D3).
        p if is_post && post_allowed && p.starts_with("/cli/project-group/") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            // 0.45.6 "Manage K2 projects" (0162): classify the credential
            // like the sidecar routes. Owner token / Connect login / a K2
            // shell-tab passport act as before; an agent passport needs
            // its workspace's switch for every mutation except `msg`
            // (`project_group_routes::dispatch_post_as`, which also holds
            // the owner-or-admin rule for dashboards/appearance, the chat
            // session author and the audit lines).
            let caller = crate::sidecar_routes::caller_from_tcp(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            if matches!(caller, crate::sidecar_routes::Caller::Invalid) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::project_group_routes::dispatch_post_as(&p_owned, &body_bytes, &caller, "tcp")
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // 0.46.1 previews — `GET /cli/push/device?deviceId=` reads a
        // phone's stored `previews` + the server's `previewsAllowed`. Same
        // caller resolution as the POSTs below (owner token → "owner", a
        // live Connect session → its username; never a param). A POST here
        // goes to the arm below, which answers 405.
        // prd-e2e-push-v1 §4a: `GET /cli/push/devices` (every phone and its
        // E2E state) and `GET /cli/push/e2e` (the server switch). Owner
        // only: the owner token or an Owner login.
        p if !is_post && (p == crate::push_routes::DEVICES_PATH || p == crate::push_routes::E2E_PATH) => {
            let owner = super::http::owner_role_identity(&query, state.token.as_str()).is_some();
            let _ = stream.read(&mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || crate::push_routes::handle_owner_get(&p_owned, owner))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse {
                    status: "500 Internal Server Error",
                    content_type: "application/json",
                    body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
                });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // 0.46.3: `GET /cli/push/log[?device=]` — the push attempt ring.
        // Owner only, like the phone list (the owner token or an Owner
        // login; an agent passport is never the owner). Memory only.
        p if !is_post && p == crate::push_routes::LOG_PATH => {
            let owner = super::http::owner_role_identity(&query, state.token.as_str()).is_some();
            let _ = stream.read(&mut buf).await;
            let params = super::http::parse_params(p, &query);
            let result = crate::push_routes::handle_log_get(&params, owner);
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        p if !is_post && p == crate::push_routes::DEVICE_PATH => {
            let username = if !super::http::token_ok(&query, state.token.as_str()) {
                None
            } else if super::http::token_is_owner(&query, state.token.as_str()) {
                Some("owner".to_string())
            } else {
                super::http::extract_token(&query).and_then(k2_core::connect_users::validate_session)
            };
            let _ = stream.read(&mut buf).await;
            let Some(username) = username else {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(p, &query);
            let result = crate::rt::spawn_blocking(move || {
                crate::push_routes::handle_device_get(&params, &username)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // Companion C4 — `/cli/push/*` mutations (register-device /
        // unregister-device). JSON-bodied POSTs; token_ok (ANY authed
        // user: owner or a live connect-user session) + require_post
        // per feedback_post_only_route_guards. The acting username is
        // resolved HERE from the session token — owner token →
        // "owner", connect-user token → its session's username — and
        // passed to the handler; the request body is never trusted
        // for attribution (D3). Handlers run in spawn_blocking
        // (SQLite writes).
        p if is_post && post_allowed && p.starts_with("/cli/push/") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let owner = super::http::token_is_owner(&query, state.token.as_str());
            let username = if owner {
                Some("owner".to_string())
            } else {
                super::http::extract_token(&query)
                    .and_then(k2_core::connect_users::validate_session)
            };
            // 0.46.3: the caller's login session (`cu_…`, never the token)
            // so a registration ends with the login that made it. None for
            // the owner token.
            let session_sid = if owner {
                None
            } else {
                super::http::extract_token(&query).map(k2_core::connect_users::session_sid)
            };
            // token_ok passed but the session vanished in between
            // (revocation race) — fail closed like the gate above.
            let Some(username) = username else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            // prd-e2e-push-v1 §4a: the E2E switch and per-device override
            // are owner-only (the owner token or an Owner login).
            let push_owner = super::http::owner_role_identity(&query, state.token.as_str()).is_some();
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::push_routes::dispatch_post_ctx(
                    &p_owned,
                    &body_bytes,
                    &username,
                    &crate::push_routes::PushCallCtx {
                        session_sid: session_sid.as_deref(),
                        owner: push_owner,
                        via_web: push_via_web,
                    },
                )
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // 0.46.8 — `/cli/people/picture*`, K2 people's profile pictures.
        // The PERSON comes from the token (owner token → `owner`, a live
        // Connect session → its login), never the body. An agent passport
        // may read (GET) and gets a named 403 `person_only` on a write. A
        // GET to the POST-only `/clear` was answered 405 before auth
        // (`get_refused`).
        p if crate::people_picture_routes::is_route(p) => {
            use crate::people_picture_routes::{Caller, MAX_BODY};
            let caller = if super::http::token_is_owner(&query, state.token.as_str()) {
                Some(Caller::Person(crate::notify_routes::Actor::owner_token()))
            } else if let Some(u) = super::http::extract_token(&query)
                .filter(|t| !t.is_empty())
                .and_then(k2_core::connect_users::validate_session)
            {
                Some(Caller::Person(crate::notify_routes::Actor::login(&u)))
            } else if scoped_hook_auth(p, &query, bearer_token.as_deref()).0 {
                Some(Caller::Agent)
            } else {
                None
            };
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            r#"{"ok":false,"error":{"code":"body_too_large","hint":"a picture upload is at most 2 MiB"}}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let Some(caller) = caller else {
                let r = crate::people_picture_routes::not_signed_in();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let p_owned = p.to_string();
            let params = super::http::parse_params(p, &query);
            let result = crate::rt::spawn_blocking(move || {
                crate::people_picture_routes::handle(is_post, &p_owned, &body_bytes, &caller, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body).await;
        }
        // prd-thread-push-notifications-v1 §5 — `/cli/notify/*` and the
        // owner-linked accounts (`/cli/owner/accounts`). GET + POST. The
        // acting PERSON comes from the token here (owner token → "owner",
        // a live Connect session → its username), never the body (TP20);
        // agent passports and app passes fail `token_ok` → 403. The
        // route_policy floors (Member / Admin / owner-token) already ran in
        // `role_gate`; the handler re-checks. A GET to the POST-only
        // `admin/set` was answered 405 before auth (`get_refused`).
        p if p.starts_with("/cli/notify/")
            || p == crate::notify_routes::OWNER_ACCOUNTS_PATH
            || p == crate::notify_routes::PEOPLE_COLOR_PATH
            || p == crate::notify_routes::PEOPLE_NAME_PATH
            || p == crate::notify_routes::OWNER_ACCOUNT_PROMPT_PATH
            || p == crate::notify_routes::OWNER_ACCOUNT_PROMPT_DISMISS_PATH =>
        {
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let actor = if super::http::token_is_owner(&query, state.token.as_str()) {
                Some(crate::notify_routes::Actor::owner_token())
            } else {
                super::http::extract_token(&query)
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|u| crate::notify_routes::Actor::login(&u))
            };
            let Some(actor) = actor else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let body_bytes = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let p_owned = p.to_string();
            let params = super::http::parse_params(p, &query);
            let result = crate::rt::spawn_blocking(move || {
                crate::notify_routes::handle_with_params(is_post, &p_owned, &body_bytes, &actor, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // homes-sync-v1 (0.46.1) — `/cli/me/homes*`: a person's own Homes
        // and devices; stash-sync-v1 (0.46.7) — `/cli/me/stash*`: their
        // prompt stash. The PERSON comes from the token (owner token →
        // `owner`; a live Connect session → its person key), never the
        // body. Anything else (agent passports, app passes, API keys) is
        // 403 `homes_person_only` / `stash_person_only`. A GET to a
        // POST-only path was answered 405 before auth (`get_refused`).
        p if crate::homes_routes::is_homes_route(p) || crate::stash_routes::is_stash_route(p) => {
            let stash = crate::stash_routes::is_stash_route(p);
            let max_body = if stash { crate::stash_routes::MAX_BODY } else { crate::homes_routes::MAX_BODY };
            let actor = if super::http::token_is_owner(&query, state.token.as_str()) {
                Some(crate::notify_routes::Actor::owner_token())
            } else {
                super::http::extract_token(&query)
                    .filter(|t| !t.is_empty())
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|u| crate::notify_routes::Actor::login(&u))
            };
            let Some(actor) = actor else {
                if is_post {
                    let _ = super::http::read_post_body_capped(&mut *stream, &mut buf, max_body).await;
                } else {
                    let _ = stream.read(&mut buf).await;
                }
                let r = if stash { crate::stash_routes::not_a_person() } else { crate::homes_routes::not_a_person() };
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, max_body).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let body = if stash {
                            r#"{"ok":false,"error":{"code":"body_too_large","hint":"stash push body over 4 MiB: split the batch"}}"#
                        } else {
                            r#"{"ok":false,"error":{"code":"body_too_large","hint":"Home sync push body over 1 MiB"}}"#
                        };
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let p_owned = p.to_string();
            let params = super::http::parse_params(p, &query);
            let result = crate::rt::spawn_blocking(move || {
                if stash {
                    crate::stash_routes::handle(is_post, &p_owned, &body_bytes, &actor, &params)
                } else {
                    crate::homes_routes::handle(is_post, &p_owned, &body_bytes, &actor, &params)
                }
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        p if crate::successor_routes::is_route(p) => crate::successor_routes::serve(&mut *stream, &mut buf, &query, state.token.as_str(), is_post, p).await,
        // The setup checklist (prd-setup-checklist-v1 C1) — `/cli/first-run/*`:
        // a person's own list. The PERSON comes from the token (owner token →
        // `owner`; a live Connect session → its person key), never the body.
        // Agent passports never get here as agents (`/cli/first-run/` is on
        // the passport denylist) and, like app passes and API keys, fail
        // `validate_session` → 403 `first_run_person_only`. The Member floor
        // already ran in `role_gate` (a Voice & Chat only login is refused
        // there). A GET to a POST route was answered 405 before auth
        // (`get_refused`).
        p if crate::first_run_routes::is_route(p) => {
            use crate::first_run_routes::MAX_BODY;
            // `format=text`: `k2 setup`'s plain lines on a 200 (no python3).
            let as_text = crate::first_run_routes::wants_text(&query);
            // Kessel at first run: the one agent-callable route in the family
            // (`k2 setup chief-of-staff`). The caller is classified from the
            // credential like `k2 agent refresh` (owner token, login, shell
            // tab, agent with its session's map key, wrong credential), and
            // the handler admits only Kessel's own pinned chat.
            if p == crate::first_run_routes::COS_PATH {
                if !is_post {
                    let r = crate::cli_response::CliResponse::method_not_allowed();
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
                let caller = crate::sidecar_routes::caller_from_tcp(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                let body_bytes = match super::http::read_post_body_capped(&mut *stream, &mut buf, MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            r#"{"ok":false,"error":{"code":"body_too_large","hint":"send {\"name\", \"about\", \"tool\"} only"}}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                };
                let result = crate::rt::spawn_blocking(move || {
                    crate::first_run_routes::handle_chief_of_staff_as(&body_bytes, &caller, as_text)
                })
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
                super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let actor = if super::http::token_is_owner(&query, state.token.as_str()) {
                Some(crate::notify_routes::Actor::owner_token())
            } else {
                super::http::extract_token(&query)
                    .filter(|t| !t.is_empty())
                    .and_then(k2_core::connect_users::validate_session)
                    .map(|u| crate::notify_routes::Actor::login(&u))
            };
            let Some(actor) = actor else {
                if is_post {
                    let _ = super::http::read_post_body_capped(&mut *stream, &mut buf, MAX_BODY).await;
                } else {
                    let _ = stream.read(&mut buf).await;
                }
                let r = crate::first_run_routes::not_a_person();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        super::http::refuse_body_too_large(
                            &mut *stream,
                            &refused,
                            "413 Payload Too Large",
                            "application/json",
                            r#"{"ok":false,"error":{"code":"body_too_large","hint":"send {\"row\": \"<id>\"} or {\"tour\": \"<id>\", \"step\": <n>} only"}}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let p_owned = p.to_string();
            let phone = crate::agent_access::phone_of(crate::agent_access::presented(&query, bearer_token.as_deref()));
            let result = crate::rt::spawn_blocking(move || {
                crate::agent_access::presence::with_answer_phone(phone, || crate::first_run_routes::handle_as(is_post, &p_owned, &body_bytes, &actor, as_text))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body)
                .await;
        }
        // C2: dual-auth (owner OR scoped) so agent-initiated compose into
        // another workspace is principal-bound and peer-gated. Compose
        // TARGET is `project=` — preserve it across stamp_principal
        // (which otherwise rewrites project to the caller's own path).
        p if is_post && post_allowed && p.starts_with("/cli/inbox/") => {
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // 0.39.45 (#35/#37): params come from the query string AND
            // the form-encoded POST body, body winning on key collision.
            // Long values (`body`, `title`) ride the body so they dodge
            // the request-head cap that silently clipped inbox memos at
            // ~2.7KB. Query-only senders (older CLIs) keep working.
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            // Preserve compose TARGET across identity stamp. Stamp rewrites
            // both keys to the caller's path — restore BOTH to the same
            // target token so need_project_path cannot prefer a stale
            // project_path and silently write to the caller's own inbox (#36).
            let compose_target = params
                .get("project")
                .or_else(|| params.get("project_path"))
                .cloned()
                .filter(|s| !s.trim().is_empty());
            // 0.46.15 (send_once): who called, from the token only, so a
            // person's idempotency key never answers another caller's.
            params.remove(crate::workspace_sessions_routes::CALLER_KIND_KEY);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
                if let Some(t) = compose_target {
                    params.insert("project".to_string(), t.clone());
                    params.insert("project_path".to_string(), t);
                }
            } else {
                let kind = match crate::sidecar_routes::caller_from_tcp(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                ) {
                    crate::sidecar_routes::Caller::Login { username } => format!("login:{username}"),
                    crate::sidecar_routes::Caller::Owner => "owner".to_string(),
                    _ => "other".to_string(),
                };
                params.insert(crate::workspace_sessions_routes::CALLER_KIND_KEY.to_string(), kind);
            }
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::inbox_routes::dispatch_post(&p_owned, &params)
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, result.status, result.content_type, &result.body).await;
        }
        // Published services — daemon-owned process + optional nested
        // hostname. Dual-auth: owner/connect-user (token_ok) OR scoped
        // hook. Stamp self-workspace for scoped callers; do not preserve
        // a foreign project=. spawn_blocking so run/start can wait the
        // probe without pinning an async worker.
        p if is_post && post_allowed && p.starts_with("/cli/publish/") => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            super::http::merge_json_object_params(&mut params, &body_bytes);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let label_caller =
                label_caller_for(scoped_principal.is_some(), &query, state.token.as_str());
            // A Member login names no workspace on a nested address (the
            // tunnel claim/unclaim rule). An agent's passport stamps its own
            // workspace above and is never asked.
            if scoped_principal.is_none()
                && matches!(p, "/cli/publish/subdomain/claim" | "/cli/publish/subdomain/unclaim")
            {
                if let Some(refused) = crate::misc_routes::member_workspace_target_refusal(&label_caller, &params) {
                    super::http::send_response(&mut *stream, refused.status, refused.content_type, &refused.body).await;
                    return DispatchOutcome::Done;
                }
            }
            // S13 (§8.2): `run` maps an agent's new --cmd onto the App rules.
            let publish_who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::label_owner::with_caller(label_caller, || {
                    crate::caller_workspace::with_request_principal(scoped_principal, || {
                        crate::publish_routes::dispatch_post_as(&p_owned, &params, publish_who)
                    })
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(
                &mut *stream,
                result.status,
                result.content_type,
                &result.body,
            )
            .await;
        }
        p if is_post && post_allowed && p.starts_with("/cli/wiki/") => {
            if !crate::wiki_routes::post_caller_ok(p, &query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            // JSON body optional: { "enabled": true, "port": 0, "project": "..." } (never `token`).
            super::http::merge_json_object_params(&mut params, &body_bytes);
            let p_owned = p.to_string();
            let result = crate::rt::spawn_blocking(move || {
                crate::wiki_routes::dispatch_post(&p_owned, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
            });
            super::http::send_response(
                &mut *stream,
                result.status,
                result.content_type,
                &result.body,
            )
            .await;
        }
        // 0.39.45 (#35/#37/#29) — live-msg POST form. Same handler as
        // the GET form (crate::cli::dispatch → workspace_routes), but
        // the message `text` (and any other param) may arrive in the
        // form-encoded POST body, dodging the request-head cap that
        // silently clipped long live messages. Body wins on collision.
        // Runs in spawn_blocking: deliver_live sleeps across its
        // inject/verify/retry windows and must not pin a runtime worker.
        //
        // C2 (0.40.45): dual-auth like mail/dns — owner/connect-user via
        // token_ok (NO principal → peer-gate bypass) OR scoped require_hook
        // (principal stamped → peer gate enforces local connection).
        p if is_post && p == "/cli/workspace/msg" => {
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            // 0.46.4 stamp-strip: identity keys come from the token only,
            // never the query or body (a Member forged the passport sender
            // `k2 msg who` shows).
            crate::caller_workspace::strip_request_stamps(&mut params);
            // Preserve recipient `workspace=` (routing); stamp identity.
            if let Some(v) = {
                let presented = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| super::http::extract_token(&query));
                presented.and_then(|t| crate::session_token::require_hook(t, p))
            } {
                params.insert("cell_session_id".to_string(), v.session_id);
            }
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            } else {
                // `k2 msg --session` reopens a past conversation for the
                // owner token or an Admin login (WS-X5): the handler reads
                // who called from this server-only key.
                let kind = match crate::sidecar_routes::caller_from_tcp(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                ) {
                    crate::sidecar_routes::Caller::Login { username } => format!("login:{username}"),
                    crate::sidecar_routes::Caller::Owner => "owner".to_string(),
                    _ => "other".to_string(),
                };
                params.insert(crate::workspace_sessions_routes::CALLER_KIND_KEY.to_string(), kind);
            }
            // 0.46.20: a login below Admin types only where it may.
            let member = match crate::session_origin::workspace_msg_floor(&[bearer_token.as_deref(), super::http::extract_token(&query)], &mut params) {
                Ok(m) => m,
                Err(r) => {
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            };
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::session_origin::with_member_delivery(member, || {
                    crate::caller_workspace::with_request_principal(scoped_principal, || crate::cli::dispatch(&p_owned, &params))
                })
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse {
                status: "500 Internal Server Error",
                content_type: "application/json",
                body: serde_json::json!({ "error": format!("worker join: {e}") })
                    .to_string(),
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        // F2 host read-back (prd-v1-api-completion §4) — `k2 respond` from a
        // NON-SANDBOXED host session, arriving over loopback TCP (host
        // sessions have no per-cell UDS jail requirement; the UDS arm in
        // `cell_server` keeps serving cells AND scoped host sessions when
        // bound). AUTH IS THE SESSION IDENTITY: only a SCOPED per-session
        // hook token (K2_HOOK_SCOPED) validates — `require_hook` structurally
        // never matches the owner token, and the owner token is deliberately
        // NOT accepted here because it names no session (identity from the
        // token, never the body — PRD §2). The append is PINNED to the
        // validated token's own session id, so a session can only ever write
        // its OWN log (cross-session append refused by construction). The
        // log is drained by `GET /v1/(w/<ws>/host-sessions|sandboxes)/<id>/messages`.
        // Body: form-encoded `message` (fallback `text`) + `final` ("1"/"true").
        // Bearer preferred; `?token=`/body `token` is the curl fallback.
        "/cli/respond" => {
            // POST-only (feedback_post_only_route_guards): a stray GET is a
            // clean 405 here, never a fall-through into the generic /cli/
            // dispatch.
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            let presented = bearer_token
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| params.get("token").cloned())
                .unwrap_or_default();
            let r = match crate::session_token::require_hook(&presented, "/cli/respond") {
                Some(validated) => {
                    let text = params
                        .get("message")
                        .or_else(|| params.get("text"))
                        .cloned()
                        .unwrap_or_default();
                    let final_ = params
                        .get("final")
                        .map(|v| {
                            let v = v.trim();
                            v == "1" || v.eq_ignore_ascii_case("true")
                        })
                        .unwrap_or(false);
                    let seq = crate::sandbox_responses::append(
                        &validated.session_id,
                        text,
                        final_,
                    );
                    // S9: work-completion reaper — non-final keeps Working;
                    // --final enters grace window (mark_complete).
                    if let Some(sid) =
                        k2_core::session::SessionId::parse(&validated.session_id)
                    {
                        crate::sandbox_reaper::on_respond(&sid, final_);
                    }
                    crate::cli_response::CliResponse::ok_json(
                        serde_json::json!({ "ok": true, "seq": seq }).to_string(),
                    )
                }
                None => crate::cli_response::CliResponse {
                    status: "403 Forbidden",
                    content_type: "application/json",
                    body: r#"{"error":"Invalid or missing auth token"}"#.to_string(),
                },
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Host-session completion lifecycle — `k2 done`. Arms Grace via
        // mark_complete ONLY; does NOT append to the respond drain ring
        // (A9: no product final message). Same scoped-hook auth as
        // `/cli/respond` (session identity from the token).
        "/cli/session/complete" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            let presented = bearer_token
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| params.get("token").cloned())
                .unwrap_or_default();
            let r = match crate::session_token::require_hook(
                &presented,
                "/cli/session/complete",
            ) {
                Some(validated) => {
                    if let Some(sid) =
                        k2_core::session::SessionId::parse(&validated.session_id)
                    {
                        crate::sandbox_reaper::mark_complete(&sid);
                    }
                    // Optional reason is logged only (v1); never a drain payload.
                    if let Some(reason) = params.get("reason").filter(|s| !s.is_empty()) {
                        k2_core::log_debug!(
                            "[session-complete] session={} reason={}",
                            validated.session_id,
                            reason
                        );
                    }
                    crate::cli_response::CliResponse::ok_json(
                        serde_json::json!({ "ok": true, "complete": true }).to_string(),
                    )
                }
                None => crate::cli_response::CliResponse {
                    status: "403 Forbidden",
                    content_type: "application/json",
                    body: r#"{"error":"Invalid or missing auth token"}"#.to_string(),
                },
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Composer Phase 1a/1c — session-scoped verified send. Mirrors the
        // /cli/workspace/msg spawn_blocking pattern (injection sleeps
        // ~520ms across its settle windows + may block on the per-session
        // lock, so it must not pin a runtime worker).
        //
        // 1c CAPABILITY GATE (D4): this route instructs an agent running
        // --dangerously-skip-permissions (= full shell+fs RCE), so the gate
        // is SERVER-ENFORCED and fails CLOSED. Authorized iff:
        //   • the OWNER token is presented (ALWAYS allowed, 1a parity), OR
        //   • a live connect-user session with role >= Member.
        // The per-agent "Let agents on other servers message this agent"
        // switch does NOT apply here (it covers
        // federated agents only). Anything else → drain-then-403.
        //
        // The if-!is_post guard is enforced by the top-level 405 gate
        // (post_allowed lists this route); we additionally pin `p ==`
        // here so only a POST reaches the handler body.
        p if is_post && p == "/cli/terminal/send-message" => {
            // Read + parse the body UP-FRONT, so a rejected request has
            // already drained its body before the 403 (mirrors
            // require_manage's drain-then-403).
            let body_bytes = super::http::read_post_body(&mut *stream, &mut buf).await;
            // Body may be form-encoded OR JSON; query is the fallback.
            // session_id/text/command — `from` is NEVER read from the body
            // (D3), it is resolved below from the token.
            let mut params = super::http::parse_params(&path, &query);
            for (k, v) in crate::agent_isolation::form_body_without_bound_passport(&body_bytes) {
                params.insert(k, v);
            }
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_slice::<serde_json::Value>(&body_bytes)
            {
                for key in ["session_id", "text", "command"] {
                    if let Some(s) = map.get(key).and_then(|v| v.as_str()) {
                        params.insert(key.to_string(), s.to_string());
                    }
                }
            }
            let session_id = params.get("session_id").cloned().unwrap_or_default();
            let text = params.get("text").cloned().unwrap_or_default();
            let command_raw = params.get("command").cloned().unwrap_or_default();

            // D4 capability decision: owner, or a Member+ login.
            let auth = super::http::authorize_send_message(&query, state.token.as_str());
            // D3 — `from` is resolved server-side ONLY, NEVER from the body:
            //   owner       → the 0.46.0 stamp rule: the linked account's
            //                 username (`person_name::sender_identity`), or "owner".
            //   connect-user → their daemon-validated username.
            // `revalidate` carries the connect-user's token so we can
            // re-check it at inject time (M2 — a user revoked mid-flight
            // must not land an injection).
            let (from, revalidate): (String, Option<String>) = match auth {
                super::http::SendMessageAuth::Owner => {
                    (crate::workspace_msg::resolve_owner_from(), None)
                }
                super::http::SendMessageAuth::ConnectUser { username } => {
                    let tok = super::http::extract_token(&query)
                        .unwrap_or_default()
                        .to_string();
                    (username, Some(tok))
                }
                super::http::SendMessageAuth::Denied => {
                    // Body already read above — respond 403 directly.
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        r#"{"error":"invalid or missing token"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            // 0.46.20: a login below Admin sends only into its own sessions
            // and agent Chats, never a shell someone else opened.
            if let Some(r) = crate::session_origin::send_message_gate(super::http::extract_token(&query), &session_id) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // Composer allowlist BEFORE spawn_blocking inject. Empty is
            // fine (plain send). Unknown (`/exit`, `/loop`, `/compact now`)
            // → 400, do not inject.
            let command = match crate::workspace_msg::normalize_composer_slash_command(&command_raw)
            {
                Ok(None) => String::new(),
                Ok(Some(c)) => c.to_string(),
                Err(_) => {
                    super::http::send_response(
                        &mut *stream,
                        "400 Bad Request",
                        "application/json",
                        r#"{"error":"unknown composer command"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
            };
            let body = crate::rt::spawn_blocking(move || {
                // M2 (inject-time half): re-validate a connect-user token
                // right before injecting. The gate validated it once, but
                // the injection blocks ~520ms+; a user revoked in that
                // window must NOT land an injection. The owner token is
                // never revoked, so `revalidate` is None for owner sends.
                if let Some(tok) = revalidate.as_deref() {
                    if k2_core::connect_users::validate_session(tok).is_none() {
                        return serde_json::json!({
                            "success": false,
                            "reason": "revoked",
                            "hint": "connect-user session was revoked before delivery"
                        })
                        .to_string();
                    }
                }
                let resp = match crate::workspace_msg::send_message_to_session_with_command(
                    &session_id,
                    &from,
                    &text,
                    &command,
                ) {
                    Ok(r) => r,
                    Err(_) => {
                        // Dispatcher already allowlisted; this is defense
                        // in depth and must still not inject.
                        return serde_json::json!({
                            "success": false,
                            "reason": "unknown_command",
                            "hint": "composer may only send /compact or /goal"
                        })
                        .to_string();
                    }
                };
                if resp.success {
                    crate::workspace_msg::persist_compose_send_after_success(
                        &session_id,
                        &from,
                        &text,
                    );
                }
                serde_json::to_string(&resp)
                    .unwrap_or_else(|_| "{\"success\":false}".to_string())
            })
            .await
            .unwrap_or_else(|e| {
                serde_json::json!({
                    "success": false,
                    "reason": "worker_join",
                    "hint": format!("{e}")
                })
                .to_string()
            });
            super::http::send_response(&mut *stream, "200 OK", "application/json", &body).await;
        }
        // Composer send history — GET last 50 sent lines for a workspace.
        // Same authorize_send_message gate as send-message (owner, or a
        // Member+ login; the federation switch does not apply).
        // Scoped API tokens stay off (not an agent verb).
        p if !is_post && p == "/cli/terminal/compose-history" => {
            let _ = stream.read(&mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let workspace_path = params.get("workspace_path").cloned().unwrap_or_default();
            let project_id = params.get("project_id").cloned().unwrap_or_default();
            match super::http::authorize_send_message(&query, state.token.as_str()) {
                super::http::SendMessageAuth::Denied => {
                    super::http::send_response(
                        &mut *stream,
                        "403 Forbidden",
                        "application/json",
                        r#"{"error":"invalid or missing token"}"#,
                    )
                    .await;
                    return DispatchOutcome::Done;
                }
                super::http::SendMessageAuth::Owner
                | super::http::SendMessageAuth::ConnectUser { .. } => {}
            }
            let body = crate::workspace_msg::compose_history_response(&project_id, &workspace_path);
            // 0.46.20: a login below Admin sees only the lines it sent itself.
            let body = match crate::session_origin::below_admin_login(super::http::extract_token(&query)) {
                Some(user) => crate::session_origin::filter_compose_history(body, &user),
                None => body,
            };
            super::http::send_response(&mut *stream, "200 OK", "application/json", &body).await;
        }
        // ── P3a (sandbox / K2-as-a-server) — API-key auth-tier MANAGEMENT.
        //
        // OWNER-TIER (F4, prd-v1-api-completion §6) + ALWAYS-ON: minting,
        // listing, and revoking keys authorizes on the owner TOKEN or an
        // Owner-ROLE connect session (`api_key_manager_identity` — the same
        // `can_change_roles` bar as /cli/users/set-role), because hosted
        // customers only ever hold the session, never the daemon token.
        // Admin-role does NOT get key management, and an API key CANNOT
        // manage keys (a `k2sk_…` token is neither the owner token nor a
        // session — this gate never consults v1_principal). A
        // must-change-password session never reaches here: the
        // `session_password_gate` chokepoint above already 403s it.
        // Always-on so the owner can pre-create keys before flipping the
        // external /v1/* surface live (harmless while /v1/* is dark). The two
        // POSTs are method-gated per-handler (require_post); `list` is a GET.
        // The minted RAW key is returned ONCE by create + never logged; the
        // resolved actor identity feeds the create/revoke audit log lines.
        p if p.starts_with("/cli/api-keys/") => {
            let r = match p {
                "/cli/api-keys/create" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::api_key_manager_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = crate::cli_response::CliResponse::forbidden();
                        super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || crate::misc_routes::handle_api_key_create(&body, &actor))
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/api-keys/revoke" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::api_key_manager_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = crate::cli_response::CliResponse::forbidden();
                        super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || crate::misc_routes::handle_api_key_revoke(&body, &actor))
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/api-keys/disable" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::api_key_manager_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = crate::cli_response::CliResponse::forbidden();
                        super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::misc_routes::handle_api_key_disable(&body, &actor)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/api-keys/enable" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::api_key_manager_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = crate::cli_response::CliResponse::forbidden();
                        super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::misc_routes::handle_api_key_enable(&body, &actor)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                // 0.45.6 — change a hire key's App access limit. Owner only
                // (same gate as create); a raise also needs the owner confirm.
                "/cli/api-keys/hire-ceiling" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::api_key_manager_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = crate::cli_response::CliResponse::forbidden();
                        super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::misc_routes::handle_api_key_hire_ceiling(&body, &actor)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/api-keys/hire-ceiling-options" => {
                    let _ = stream.read(&mut buf).await;
                    if super::http::api_key_manager_identity(&query, state.token.as_str()).is_none() {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        crate::rt::spawn_blocking(crate::misc_routes::handle_api_key_hire_ceiling_options)
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                "/cli/api-keys/list" => {
                    // GET, owner-tier. Drain the peeked head then gate.
                    let _ = stream.read(&mut buf).await;
                    if super::http::api_key_manager_identity(&query, state.token.as_str()).is_none() {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        crate::rt::spawn_blocking(crate::misc_routes::handle_api_key_list)
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                _ => {
                    let _ = stream.read(&mut buf).await;
                    crate::cli_response::CliResponse::not_found()
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Per-workspace hosted-mail manage toggle. Dedicated arm:
        // `token_is_owner_or_admin` (Owner|Admin humans) else
        // mail_dual_auth_failure. GET 405. Not an agent verb. Not
        // `workspace/set`. Not `/cli/dns-manage` (POST, Admin since 0.44.4).
        p if p == "/cli/mail-manage" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let f = mail_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, f.status, f.content_type, &f.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let cred = crate::agent_access::presence::credential_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let r = crate::rt::spawn_blocking(move || {
                crate::agent_access::presence::mail_manage_door(&cred, &body, || crate::mail_routes::handle_mail_manage(&body))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Chunk 2.2 — owner-only writer for `projects.agents_can_manage_skin`.
        // Dedicated arm: `owner_role_identity` else `skin_dual_auth_failure`.
        // GET 405. Not an agent verb. Not `workspace/set`.
        p if p == "/cli/agents-manage-skin" => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            // 0.46.3: a wrapper for switch 1 "Build and run Apps"
            // (prd-agent-app-permissions-v1 §10 A); the owner only.
            let Some(by) = super::http::owner_role_identity(&query, state.token.as_str()) else {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, f.status, f.content_type, &f.body)
                    .await;
                return DispatchOutcome::Done;
            };
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let cred = crate::agent_access::presence::credential_from_tcp(p, &query, bearer_token.as_deref(), state.token.as_str());
            let r = crate::rt::spawn_blocking(move || {
                crate::agent_access::presence::skin_build_door(&cred, &body, || crate::skin_routes::handle_agents_manage_skin(&body, &by))
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Skin slice 1+2+3+123 — guest list, k2skn_ passes, Caddy front door,
        // Hydra OIDC sidecar. GET users/tokens: owner_role_identity OR scoped
        // hook (workspace agent passport). Admin/Member connect sessions stay
        // 403. Manage mutations: owner_or_skin_manage_hook_scoped (owner OR hook +
        // this workspace's Agent-tab column ON). GET/POST front-door + hydra
        // and `/cli/skin/grants*` stay owner_role_identity even when the
        // toggle is ON. Skin tokens themselves never manage the roster.
        // Mutations POST-only; GET twins 405. Grants do not change login.
        // app-mobile-access-v1 (0.46.3): discovery, device sign-in, the
        // owner's People grid and the suggested role templates
        // (`app_mobile_routes`). Exact arms before the `/cli/skin` prefix.
        crate::app_mobile_routes::APP_INFO => {
            let _ = stream.read(&mut buf).await;
            let params = super::http::parse_params(&path, &query);
            let r = crate::rt::spawn_blocking(move || crate::app_mobile_routes::app_info(&params))
                .await
                .unwrap_or(None);
            match r {
                Some(r) => super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await,
                // Nothing listed for that id: exactly a route that doesn't exist.
                None => {
                    let r = crate::cli_response::CliResponse::not_found();
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await
                }
            }
        }
        crate::app_mobile_routes::REFRESH => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            // 0.46.11: on an App's gateway link the App is the link's (a
            // BFF sends its App pass; the body's `app` can't name another).
            let link_app = if ingress == Ingress::App { crate::apps::gateway::current().map(|l| l.service_id.clone()) } else { None };
            let r = crate::rt::spawn_blocking(move || crate::app_mobile_routes::handle_refresh(&body, link_app.as_deref()))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            if r.status.starts_with("401") {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if crate::app_mobile_routes::PASS_ROUTES.contains(&p) => {
            let body = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let r = if presented.is_some_and(k2_core::skin::is_skin_token) {
                // Task-local link context: resolve here, not on the worker.
                match presented.and_then(crate::apps::gateway::resolve_pass) {
                    Some(pass) => {
                        let route = p.to_string();
                        crate::rt::spawn_blocking(move || crate::app_mobile_routes::handle_pass(&route, &pass, is_post, &body))
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                    None => crate::skin_routes::revoked_skin_response(),
                }
            } else {
                crate::app_mobile_routes::pass_required()
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // app-user-profile (0.46.5): a person's own profile and sessions.
        // A guest session pass only (the handler checks), any door.
        p if crate::app_profile_routes::PASS_ROUTES.contains(&p) => {
            if crate::app_profile_routes::POST_ROUTES.contains(&p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::app_profile_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::app_profile_routes::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let r = match presented {
                Some(t) if k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t) => {
                    // Task-local link context: resolve here, not on the worker.
                    match crate::apps::gateway::resolve_pass(t) {
                        Some(pass) => {
                            let route = p.to_string();
                            let params = super::http::parse_params(&path, &query);
                            crate::rt::spawn_blocking(move || crate::app_profile_routes::handle_pass(&route, &pass, is_post, &body, &params))
                                .await
                                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                        }
                        None => crate::skin_routes::revoked_skin_response(),
                    }
                }
                Some(_) => crate::app_profile_routes::guest_required(),
                None => crate::app_profile_routes::pass_required(),
            };
            send_with_retry_after(&mut *stream, &r).await;
        }
        // 0.46.9: a person deletes their own account (App Store 5.1.1(v)),
        // and a person's device sends a client log bundle. A guest session
        // pass only (the handlers check), any door. Never cached.
        p if crate::app_account_deletion::PASS_ROUTES.contains(&p) || crate::app_client_logs::PASS_ROUTES.contains(&p) => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let deletion = crate::app_account_deletion::PASS_ROUTES.contains(&p);
            let cap = if deletion { crate::app_account_deletion::MAX_BODY } else { crate::app_client_logs::MAX_BODY };
            let body = match super::http::read_post_body_capped(&mut *stream, &mut buf, cap).await {
                Ok(b) => b,
                Err(refused) => {
                    let r = if deletion { crate::app_account_deletion::too_large() } else { crate::app_client_logs::too_large() };
                    super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            };
            let presented = super::http::extract_token(&query);
            let r = match presented {
                Some(t) if k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t) => {
                    // Task-local link context: resolve here, not on the worker.
                    match crate::apps::gateway::resolve_pass(t) {
                        Some(pass) => {
                            let route = p.to_string();
                            let link_app = crate::apps::gateway::current().map(|l| l.service_id.clone());
                            if deletion {
                                let ctx = crate::app_account_deletion::Ctx {
                                    link_app,
                                    ip: client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string()),
                                };
                                crate::rt::spawn_blocking(move || crate::app_account_deletion::handle_pass(&route, &pass, is_post, &body, &ctx))
                                    .await
                                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                            } else {
                                let ctx = crate::app_client_logs::Ctx { link_app };
                                crate::rt::spawn_blocking(move || crate::app_client_logs::handle_pass(&route, &pass, is_post, &body, &ctx))
                                    .await
                                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                            }
                        }
                        None => crate::skin_routes::revoked_skin_response(),
                    }
                }
                Some(_) if deletion => crate::app_account_deletion::guest_required(),
                Some(_) => crate::app_client_logs::guest_required(),
                None if deletion => crate::app_account_deletion::pass_required(),
                None => crate::app_client_logs::pass_required(),
            };
            if r.status.starts_with("401") && deletion {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, "Cache-Control: no-store\r\n").await;
        }
        // 0.46.9: `k2 app set`, `k2 app account-deletion`, `k2 app logs
        // --client`. The owner, a login, or the App's own agent (the
        // handlers check who may write).
        p if crate::app_account_deletion::OWNER_ROUTES.contains(&p) || p == crate::app_client_logs::LIST => {
            if crate::app_account_deletion::OWNER_POST_ROUTES.contains(&p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::app_account_deletion::MAX_BODY).await {
                    Ok(b) => b,
                    Err(refused) => {
                        let r = crate::app_account_deletion::too_large();
                        super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let route = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                if route == crate::app_client_logs::LIST {
                    crate::app_client_logs::handle_list(&who, is_post, &params)
                } else {
                    crate::app_account_deletion::handle_owner(&route, &who, is_post, &body, &params)
                }
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // app-user-profile P6 (owner): a person's profile, picture and
        // sessions as the owner sees and ends them.
        crate::app_profile_routes::OWNER_PROFILE => {
            let _ = stream.read(&mut buf).await;
            let r = if super::http::owner_role_identity(&query, state.token.as_str()).is_some() {
                let params = super::http::parse_params(&path, &query);
                crate::rt::spawn_blocking(move || crate::app_profile_routes::handle_owner_profile(&params))
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
            } else {
                skin_dual_auth_failure(&query, bearer_token.as_deref())
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.46.8: a person's sessions in one App, for the owner and for an
        // App's own agent ("Let this agent manage its Apps' users"; the
        // handler holds it to its own App's guests).
        crate::app_profile_routes::USER_SESSIONS => {
            let _ = stream.read(&mut buf).await;
            let r = match owner_or_skin_manage_hook_scoped(crate::app_profile_routes::USER_SESSIONS, &query, bearer_token.as_deref(), state.token.as_str()) {
                Ok((_, agent_ws)) => {
                    let params = super::http::parse_params(&path, &query);
                    crate::rt::spawn_blocking(move || crate::app_profile_routes::handle_user_sessions(agent_ws.as_deref(), &params))
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                Err(f) => f,
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        crate::app_profile_routes::USER_SESSIONS_REVOKE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = match owner_or_skin_manage_hook_scoped(crate::app_profile_routes::USER_SESSIONS_REVOKE, &query, bearer_token.as_deref(), state.token.as_str()) {
                Ok((actor, agent_ws)) => crate::rt::spawn_blocking(move || {
                    crate::app_profile_routes::handle_user_sessions_revoke(agent_ws.as_deref(), &body, &actor)
                })
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e)),
                Err(f) => f,
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if p == crate::app_profile_routes::OWNER_IMAGE_CLEAR || p == crate::app_profile_routes::OWNER_SESSIONS_REVOKE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = match super::http::owner_role_identity(&query, state.token.as_str()) {
                Some(actor) => {
                    let route = p.to_string();
                    crate::rt::spawn_blocking(move || {
                        if route == crate::app_profile_routes::OWNER_IMAGE_CLEAR {
                            crate::app_profile_routes::handle_owner_image_clear(&body, &actor)
                        } else {
                            crate::app_profile_routes::handle_owner_sessions_revoke(&body, &actor)
                        }
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                None => skin_dual_auth_failure(&query, bearer_token.as_deref()),
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // prd-custom-app-push-v1 (0.46.4): a guest's own push device. A
        // guest session pass only (the handler checks), any door.
        p if crate::app_push::guest_routes::PASS_ROUTES.contains(&p) => {
            if crate::app_push::guest_routes::POST_ROUTES.contains(&p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::app_push::owner_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::app_push::owner_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let r = match presented {
                None => crate::app_push::guest_routes::pass_required(),
                Some(t) if k2_core::skin::is_skin_token(t) => match crate::apps::gateway::resolve_pass(t) {
                    Some(pass) => {
                        let route = p.to_string();
                        let params = super::http::parse_params(&path, &query);
                        // The link's App, read on this task (task-local).
                        let link_app = crate::apps::gateway::current().map(|l| l.service_id.clone());
                        crate::rt::spawn_blocking(move || {
                            crate::app_push::guest_routes::handle_pass(&route, &pass, link_app.as_deref(), is_post, &body, &params)
                        })
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                    None => crate::skin_routes::revoked_skin_response(),
                },
                Some(_) => crate::app_push::guest_routes::not_a_pass(),
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Email Notifications (0.46.5): the App's own `email.send/status/log`
        // on its link (its pass with email:send; the handler checks).
        p if crate::email_notify::box_enabled() && crate::email_notify::link_routes::PASS_ROUTES.contains(&p) => {
            if crate::email_notify::link_routes::POST_ROUTES.contains(&p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::email_notify::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::email_notify::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let r = match presented {
                None => crate::email_notify::link_routes::pass_required(),
                Some(t) if k2_core::skin::is_skin_token(t) => match crate::apps::gateway::resolve_pass(t) {
                    Some(pass) => {
                        let route = p.to_string();
                        let params = super::http::parse_params(&path, &query);
                        // The link's App, read on this task (task-local).
                        let link_app = crate::apps::gateway::current().map(|l| l.service_id.clone());
                        crate::rt::spawn_blocking(move || {
                            crate::email_notify::link_routes::handle_pass(&route, &pass, link_app.as_deref(), is_post, &body, &params)
                        })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                    None => crate::skin_routes::revoked_skin_response(),
                },
                Some(_) => crate::email_notify::link_routes::not_a_pass(),
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // prd-app-phone-pairing-v1 (0.46.5): a person's own web session
        // starts, polls and cancels a phone pairing (the handler checks the
        // pass: a guest session of this App only). The answer carries the
        // one-time code: never cached.
        p if crate::app_pairing::guest_routes::PASS_ROUTES.contains(&p) => {
            if crate::app_pairing::guest_routes::POST_ROUTES.contains(&p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::app_pairing::guest_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::app_pairing::guest_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let r = match presented {
                None => crate::app_pairing::guest_routes::pass_required(),
                Some(t) if k2_core::skin::is_skin_token(t) => match crate::apps::gateway::resolve_pass(t) {
                    Some(pass) => {
                        let route = p.to_string();
                        let params = super::http::parse_params(&path, &query);
                        let ctx = crate::app_pairing::guest_routes::Ctx {
                            link_app: crate::apps::gateway::current().map(|l| l.service_id.clone()),
                            ip: client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string()),
                        };
                        crate::rt::spawn_blocking(move || {
                            crate::app_pairing::guest_routes::handle_pass(&route, &pass, is_post, &body, &params, &ctx)
                        })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                    None => crate::skin_routes::revoked_skin_response(),
                },
                Some(_) => crate::app_pairing::guest_routes::not_a_pass(),
            };
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, "Cache-Control: no-store\r\n").await;
        }
        // prd-app-phone-pairing-v1: the phone checks and redeems a code
        // (Public: the one-time code is the credential). Open with web
        // access off, like /cli/skin/login. The redeem's answer carries a
        // pass and a refresh token: never cached.
        p if crate::app_pairing::guest_routes::PUBLIC_ROUTES.contains(&p) => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::app_pairing::guest_routes::MAX_BODY).await {
                Ok(b) => b,
                Err(_) => {
                    let r = crate::app_pairing::guest_routes::too_large();
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            };
            let check = p == crate::app_pairing::guest_routes::CHECK;
            let r = app_pair_public(&state.login_limiter, &*stream, ingress, &headers_blob, body, check).await;
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, "Cache-Control: no-store\r\n").await;
        }
        // prd-app-phone-pairing-v1: `k2 app pairing …` for the owner,
        // Admins and the App's agent. Caller rules live in the handler.
        p if crate::app_pairing::owner_routes::is_route(p) => {
            if crate::app_pairing::owner_routes::is_post_route(p) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body_bytes = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::app_pairing::owner_routes::MAX_BODY).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::app_pairing::owner_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || crate::app_pairing::owner_routes::handle(&p_owned, who, &body_bytes, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        crate::app_mobile_routes::ACCESS => {
            let _ = stream.read(&mut buf).await;
            let r = if super::http::owner_role_identity(&query, state.token.as_str()).is_some() {
                let params = super::http::parse_params(&path, &query);
                crate::rt::spawn_blocking(move || crate::app_mobile_routes::handle_access_get(&params))
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
            } else {
                skin_dual_auth_failure(&query, bearer_token.as_deref())
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if p == crate::app_mobile_routes::ACCESS_SETTINGS || p == crate::app_mobile_routes::ACCESS_DEVICE_REVOKE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = match super::http::owner_role_identity(&query, state.token.as_str()) {
                Some(actor) => {
                    let route = p.to_string();
                    crate::rt::spawn_blocking(move || {
                        if route == crate::app_mobile_routes::ACCESS_SETTINGS {
                            crate::app_mobile_routes::handle_access_settings(&body, &actor)
                        } else {
                            crate::app_mobile_routes::handle_access_device_revoke(&body, &actor)
                        }
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                None => skin_dual_auth_failure(&query, bearer_token.as_deref()),
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        crate::app_mobile_routes::ACCESS_LISTED => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
            let r = crate::rt::spawn_blocking(move || crate::app_mobile_routes::handle_access_listed(&body, &who))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        crate::app_mobile_routes::ROLES_SUGGEST => {
            let _ = stream.read(&mut buf).await;
            let (ok, _) = owner_or_scoped_hook_auth(&path, &query, bearer_token.as_deref(), state.token.as_str());
            let r = if ok {
                crate::app_mobile_routes::handle_roles_suggest()
            } else {
                skin_dual_auth_failure(&query, bearer_token.as_deref())
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        crate::app_mobile_routes::ROLES_FROM_TEMPLATE => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(&path, &query, bearer_token.as_deref(), state.token.as_str()) {
                Ok(a) => a,
                Err(f) => {
                    let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                    super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                    return DispatchOutcome::Done;
                }
            };
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = crate::rt::spawn_blocking(move || {
                crate::skin_routes::stamp_actor(
                    crate::skin_routes::agent_scoped(
                        agent_ws.as_deref(),
                        crate::app_mobile_routes::ROLES_FROM_TEMPLATE,
                        &body,
                        &actor,
                        crate::app_mobile_routes::handle_roles_from_template,
                    ),
                    &actor,
                )
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Sew 0.6.0: chat.channels / chat.setChannels, an App's own pass in
        // its own App-governed Space (floor NoLogin; the handler refuses the
        // rest). Its own arm: these paths don't start with /cli/skin.
        p if crate::governed_app_routes::is_route(p) => {
            let body = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let route = p.to_string();
            let r = if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                let link = crate::guest_rooms_routes::OnLink::current();
                crate::governed_app_routes::handle(&route, pass, link, is_post, body).await
            } else {
                crate::governed_app_routes::app_pass_required()
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Sew for Apps A6 (0.46.6): the chat identity map, an App's own pass
        // with chat:read (floor NoLogin; the handler refuses). Its own arm:
        // these paths don't start with /cli/skin (inside that branch they
        // were never reached, and an App's pass got the catch-all's 403).
        crate::chat_map_routes::MEMBER | crate::chat_map_routes::WHOIS | crate::chat_map_routes::SPACE => {
            let body = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let r = if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                let params = super::http::parse_params(&path, &query);
                let link = crate::guest_rooms_routes::OnLink::current();
                let route = path.clone();
                crate::rt::spawn_blocking(move || crate::chat_map_routes::handle(&route, pass, link.as_ref(), is_post, &body, &params))
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
            } else {
                crate::chat_map_routes::app_pass_required()
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Sew 0.9.0 (recording in Apps, K-d): recordings.list / get /
        // transcript, an App's own pass with server_read (floor NoLogin; the
        // handler refuses the rest). Its own arm, as above (B9): a
        // `/cli/sew/app/*` path never reaches the `/cli/sew` family.
        crate::sew::app_recordings::LIST | crate::sew::app_recordings::ONE | crate::sew::app_recordings::TRANSCRIPT => {
            if is_post {
                let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
            } else {
                let _ = stream.read(&mut buf).await;
            }
            let presented = super::http::extract_token(&query);
            let r = if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                let params = super::http::parse_params(&path, &query);
                let link = crate::guest_rooms_routes::OnLink::current();
                crate::sew::app_recordings::handle(&path, pass, link, is_post, &params).await
            } else {
                crate::sew::app_recordings::app_pass_required()
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // Sew 0.9.0: recordings.events, the App's feed (a WebSocket; its
        // refusals are answered before the upgrade).
        crate::sew::app_recordings::EVENTS => {
            let presented = super::http::extract_token(&query);
            if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                let link = crate::guest_rooms_routes::OnLink::current();
                let params = super::http::parse_params(&path, &query);
                crate::sew::app_recordings::serve_events(stream, pass, link, &params).await;
            } else {
                let _ = stream.read(&mut buf).await;
                let r = crate::sew::app_recordings::app_pass_required();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
            }
            return DispatchOutcome::Done;
        }
        // Sew for Apps A9 (0.46.6): chat.createChannel, an App's own pass
        // with chat:channels, its own Space only (floor NoLogin; the handler
        // refuses the rest). Two mgmt calls: async. Its own arm, as above.
        crate::chat_channel_routes::ROUTE => {
            let body = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = super::http::extract_token(&query);
            let r = if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                let link = crate::guest_rooms_routes::OnLink::current();
                crate::chat_channel_routes::handle(pass, link, is_post, body).await
            } else {
                crate::chat_channel_routes::app_pass_required()
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if p.starts_with("/cli/skin") => {
            let r = match p {
                // Room-scope R6 (0.46.1): any live pass reads its own view.
                crate::skin_me_routes::ROUTE => {
                    let _ = stream.read(&mut buf).await;
                    super::pass_read::answer(&query, crate::skin_me_routes::handle).await
                }
                // Supabase-compatible layer S3 (lane A): a claims token for
                // the person whose session pass the App's server presents,
                // on its gateway link only (`k2.set_claims` checks it).
                crate::apps::compat::identity_token::ROUTE => {
                    let _ = stream.read(&mut buf).await;
                    super::pass_read::answer(&query, crate::apps::compat::identity_token::handle).await
                }
                // App users' personal wallets (0.46.3): `wallet.*` with an
                // App user's OWN login session pass, self-scoped. Anything
                // else (Connect login, owner token, passport, an App's own
                // pass) is `person_pass_required` in the handler.
                sp if crate::person_wallet_routes::is_skin_route(sp) => {
                    let body = if is_post {
                        match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::person_wallet_routes::MAX_BODY).await {
                            Ok(b) => b,
                            Err(refused) => {
                                let r = crate::person_wallet_routes::too_large();
                                super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body).await;
                                return DispatchOutcome::Done;
                            }
                        }
                    } else {
                        let _ = stream.read(&mut buf).await;
                        Vec::new()
                    };
                    let presented = super::http::extract_token(&query);
                    let skin_pass = presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t));
                    let pass = if skin_pass { presented.and_then(crate::apps::gateway::resolve_pass) } else { None };
                    if skin_pass && pass.is_none() {
                        crate::skin_routes::revoked_skin_response()
                    } else {
                        let params = super::http::parse_params(&path, &query);
                        let route = sp.to_string();
                        crate::rt::spawn_blocking(move || crate::person_wallet_routes::handle_skin(&route, pass, is_post, &body, &params))
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                // RS-A15 (0.46.1): an App reads and sets its own guests'
                // rooms with its own pass (link or remote) under the
                // owner's `guests-rooms` grant. Never a guest's pass, the
                // owner token or a login (floor NoLogin; handler refuses).
                // Sew for Apps A2 (0.46.6): an App gives its own guests chat
                // with its own pass under the owner's `guests-chat` grant.
                // Never a guest's pass, the owner token or a login (floor
                // NoLogin; the handler refuses).
                crate::guest_chat_routes::ROUTE => {
                    let body = if is_post {
                        super::http::read_post_body(&mut *stream, &mut buf).await
                    } else {
                        let _ = stream.read(&mut buf).await;
                        Vec::new()
                    };
                    let presented = super::http::extract_token(&query);
                    if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                        let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                        let params = super::http::parse_params(&path, &query);
                        let link = crate::guest_rooms_routes::OnLink::current();
                        crate::rt::spawn_blocking(move || {
                            crate::guest_chat_routes::handle(pass, link.as_ref(), is_post, &body, &params)
                        })
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    } else {
                        crate::guest_chat_routes::app_pass_required()
                    }
                }
                crate::guest_rooms_routes::ROUTE => {
                    let body = if is_post {
                        super::http::read_post_body(&mut *stream, &mut buf).await
                    } else {
                        let _ = stream.read(&mut buf).await;
                        Vec::new()
                    };
                    let presented = super::http::extract_token(&query);
                    if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                        let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                        let params = super::http::parse_params(&path, &query);
                        // The link is task-local: read it here, not on the blocking thread.
                        let link = crate::guest_rooms_routes::OnLink::current();
                        crate::rt::spawn_blocking(move || {
                            crate::guest_rooms_routes::handle(pass, link.as_ref(), is_post, &body, &params)
                        })
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    } else {
                        crate::guest_rooms_routes::app_pass_required()
                    }
                }
                // prd-app-caps-0464-v1 AC1/AC2 (0.46.4): app.rooms and
                // guests.list, the App's own pass only (floor NoLogin; the
                // handler refuses everything else). GET only.
                crate::guest_rooms_routes::APP_ROOMS_ROUTE | crate::guest_rooms_routes::LIST_ROUTE => {
                    let _ = stream.read(&mut buf).await;
                    let presented = super::http::extract_token(&query);
                    if presented.is_some_and(|t| k2_core::skin::is_skin_token(t) && !k2_core::skin::is_api_key_prefix(t)) {
                        let pass = presented.and_then(crate::apps::gateway::resolve_pass);
                        let params = super::http::parse_params(&path, &query);
                        let link = crate::guest_rooms_routes::OnLink::current();
                        let route = p.to_string();
                        crate::rt::spawn_blocking(move || {
                            crate::guest_rooms_routes::handle_read(&route, pass, link.as_ref(), is_post, &params)
                        })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    } else {
                        crate::guest_rooms_routes::app_pass_required()
                    }
                }
                // Room-scope R9/R16 (0.46.1): room.members, app.self and
                // app.usage for a pass (the handler checks rooms, caps and
                // the link); anything else is `skin_token`.
                sp if crate::apps::surfaces::PASS_ROUTES.contains(&sp) => {
                    let _ = stream.read(&mut buf).await;
                    let presented = super::http::extract_token(&query);
                    if presented.is_some_and(k2_core::skin::is_skin_token) {
                        match presented.and_then(crate::apps::gateway::resolve_pass) {
                            Some(pass) => {
                                let params = super::http::parse_params(&path, &query);
                                let route = sp.to_string();
                                // Task-local: read it here, not on the blocking worker.
                                let link = crate::apps::gateway::current();
                                crate::rt::spawn_blocking(move || crate::apps::surfaces::handle_pass(&route, &pass, &params, link.as_deref()))
                                    .await
                                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                            }
                            None => crate::skin_routes::revoked_skin_response(),
                        }
                    } else {
                        crate::apps::surfaces::forbidden(sp)
                    }
                }
                // 0.46.3 App project chat (App only): project.list / read /
                // post / markRead for a pass; the handler applies the
                // all-members rule and answers an unreadable project like
                // an unknown one. Anything but a pass is `skin_token`.
                sp if crate::apps::project_chat::PASS_ROUTES.contains(&sp) => {
                    if crate::apps::project_chat::is_post_route(sp) && !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let body = if is_post {
                        super::http::read_post_body(&mut *stream, &mut buf).await
                    } else {
                        let _ = stream.read(&mut buf).await;
                        Vec::new()
                    };
                    let presented = super::http::extract_token(&query);
                    if presented.is_some_and(k2_core::skin::is_skin_token) {
                        match presented.and_then(crate::apps::gateway::resolve_pass) {
                            Some(pass) => {
                                let params = super::http::parse_params(&path, &query);
                                let route = sp.to_string();
                                crate::rt::spawn_blocking(move || crate::apps::project_chat::handle_pass(&route, &pass, &params, &body))
                                    .await
                                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                            }
                            None => crate::skin_routes::revoked_skin_response(),
                        }
                    } else {
                        crate::apps::project_chat::forbidden(sp)
                    }
                }
                "/cli/skin/agents" => {
                    let _ = stream.read(&mut buf).await;
                    let presented = super::http::extract_token(&query);
                    if presented.is_some_and(k2_core::skin::is_skin_token) {
                        match presented.and_then(crate::apps::gateway::resolve_pass) {
                            Some(pass) => {
                                crate::rt::spawn_blocking(move || {
                                    crate::skin_routes::handle_agents_get(&pass)
                                })
                                .await
                                .unwrap_or_else(|e| {
                                    crate::cli_response::CliResponse::internal_error(e)
                                })
                            }
                            None => crate::skin_routes::revoked_skin_response(),
                        }
                    } else {
                        crate::skin_routes::skin_agents_forbidden()
                    }
                }
                "/cli/skin/users" if is_post => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let session = crate::session_token::require_hook(presented_bearer(&query, bearer_token.as_deref()), p).map(|v| v.session_id);
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::apps::user_hold::scoped("/cli/skin/users", agent_ws.as_deref(), session.as_deref(), &body, || {
                                crate::skin_routes::handle_users_post_as(agent_ws.as_deref(), &body, &actor)
                            }),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users" => {
                    let _ = stream.read(&mut buf).await;
                    // 0.46.6: an Admin login lists App users too (read only).
                    let (ok, _) = if super::http::owner_or_admin_role_identity(&query, state.token.as_str()).is_some() {
                        (true, None)
                    } else {
                        owner_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str())
                    };
                    if !ok {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_users_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                // agent-app-users S5: the owner, or an agent with "manage
                // Apps" for its own workspace's Apps (checked in the handler).
                crate::app_user_invites::INVITE_ROUTE => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(p, &query, bearer_token.as_deref(), state.token.as_str()) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::app_user_invites::handle_invite(&body, &actor, agent_ws.as_deref(), is_post),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                // The owner's reset, or an Admin's (never on a box login: the
                // handler's `owner_or_admin_for`). An agent with the App-users
                // switch starts the App's own reset instead: never this link.
                crate::app_user_invites::RESET_LINK_ROUTE => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_admin_or_app_users_hook_scoped(p, &query, bearer_token.as_deref(), state.token.as_str()) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let session = crate::session_token::require_hook(presented_bearer(&query, bearer_token.as_deref()), p).map(|v| v.session_id);
                    crate::rt::spawn_blocking(move || {
                        let r = match agent_ws.as_deref() {
                            // 0.46.14: a login of its own App reaching another workspace's room is held (`user_hold`).
                            Some(ws) => crate::apps::user_hold::reset(ws, session.as_deref(), &body, &actor, is_post),
                            None => crate::app_user_invites::handle_reset_link(&body, &actor, is_post),
                        };
                        crate::skin_routes::stamp_actor(r, &actor)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                // agent-app-users: an App's invite settings (the owner, or the
                // App's own agent with switch 2; checked in the handler).
                crate::app_user_invites::SETTINGS_ROUTE => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let who = crate::caller_who::who_from_tcp(&query, bearer_token.as_deref(), state.token.as_str());
                    crate::rt::spawn_blocking(move || crate::app_user_invites::handle_settings(&body, &who, is_post))
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users/rooms" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/users/rooms", &body, &actor, crate::skin_routes::handle_users_rooms),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users/password" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_admin_or_app_users_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let session = crate::session_token::require_hook(presented_bearer(&query, bearer_token.as_deref()), p).map(|v| v.session_id);
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::apps::user_hold::scoped("/cli/skin/users/password", agent_ws.as_deref(), session.as_deref(), &body, || {
                                crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/users/password", &body, &actor, crate::skin_routes::handle_users_password)
                            }),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users/unlock" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_admin_or_app_users_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/users/unlock", &body, &actor, crate::skin_routes::handle_users_unlock)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users/email" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/users/email", &body, &actor, crate::skin_routes::handle_users_email),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users/full-name" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // The owner, or (0.46.4) an agent with "Let this agent
                    // manage its Apps' users", on its own workspace's guests
                    // only (`agent_scoped`).
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(p, &query, bearer_token.as_deref(), state.token.as_str()) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(&mut *stream, f.status, f.content_type, &f.body).await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(
                                agent_ws.as_deref(),
                                "/cli/skin/users/full-name",
                                &body,
                                &actor,
                                crate::skin_routes::handle_users_full_name,
                            ),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users/agent" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // Owner-role only, like full-name: the mark decides whether
                    // a principal's db calls read as a person or an agent, so a
                    // scoped hook (even with agents_can_manage_skin ON), a pass
                    // and the app gateway are refused.
                    let Some(actor) =
                        super::http::owner_role_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                        super::http::send_response(
                            &mut *stream,
                            f.status,
                            f.content_type,
                            &f.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::handle_users_agent(&body, &actor),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/users/remove" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let session = crate::session_token::require_hook(presented_bearer(&query, bearer_token.as_deref()), p).map(|v| v.session_id);
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::apps::user_hold::scoped("/cli/skin/users/remove", agent_ws.as_deref(), session.as_deref(), &body, || {
                                crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/users/remove", &body, &actor, crate::skin_routes::handle_users_remove)
                            }),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/roles" if is_post => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/roles", &body, &actor, crate::skin_routes::handle_roles_post),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/roles" => {
                    let _ = stream.read(&mut buf).await;
                    let (ok, _) = owner_or_scoped_hook_auth(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    );
                    if !ok {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_roles_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                "/cli/skin/roles/update" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/roles/update", &body, &actor, crate::skin_routes::handle_roles_update),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/roles/remove" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/roles/remove", &body, &actor, crate::skin_routes::handle_roles_remove),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/roles/assign" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let session = crate::session_token::require_hook(presented_bearer(&query, bearer_token.as_deref()), p).map(|v| v.session_id);
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::apps::user_hold::scoped("/cli/skin/roles/assign", agent_ws.as_deref(), session.as_deref(), &body, || {
                                crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/roles/assign", &body, &actor, crate::skin_routes::handle_roles_assign)
                            }),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/roles/unassign" | crate::skin_routes::grants_role::GRANTS_ROLE => { // 0.46.16: also `k2 app grant role`
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let (body, path) = (super::http::read_post_body(&mut *stream, &mut buf).await, p.to_string());
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::grants_role::unassign_or_role(agent_ws.as_deref(), &path, &body, &actor),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/roles/room" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let session = crate::session_token::require_hook(presented_bearer(&query, bearer_token.as_deref()), p).map(|v| v.session_id);
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::apps::role_room_hold::scoped(agent_ws.as_deref(), session.as_deref(), &body, &actor), &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                // R3 (RS-A1..A3): one room line's folders on a role.
                "/cli/skin/roles/paths" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin/roles/paths", &body, &actor, crate::skin_routes::handle_roles_paths),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/grants" if is_post => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::owner_role_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                        super::http::send_response(
                            &mut *stream,
                            f.status,
                            f.content_type,
                            &f.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::handle_grants_post(&body, &actor),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/grants" => {
                    let _ = stream.read(&mut buf).await;
                    if super::http::owner_role_identity(&query, state.token.as_str()).is_none() {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_grants_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                // An agent's `k2 app grant list`: its own workspace's Apps.
                crate::skin_routes::GRANTS_OWN => {
                    let _ = stream.read(&mut buf).await;
                    if is_post {
                        crate::cli_response::CliResponse::method_not_allowed()
                    } else {
                        match scoped_hook_auth(p, &query, bearer_token.as_deref()) {
                            (true, Some(principal)) => crate::rt::spawn_blocking(move || {
                                crate::skin_routes::handle_grants_own(&principal.workspace_uuid)
                            })
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e)),
                            _ => skin_dual_auth_failure(&query, bearer_token.as_deref()),
                        }
                    }
                }
                // Sew S27: grant-hook status + log (owner-tier reads).
                "/cli/skin/grant-hooks" => {
                    let _ = stream.read(&mut buf).await;
                    if super::http::owner_role_identity(&query, state.token.as_str()).is_none() {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_grant_hooks_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                "/cli/skin/grant-hooks/log" => {
                    let _ = stream.read(&mut buf).await;
                    if super::http::owner_role_identity(&query, state.token.as_str()).is_none() {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        let q = query.to_string();
                        crate::rt::spawn_blocking(move || {
                            crate::skin_routes::handle_grant_hooks_log(&q)
                        })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                "/cli/skin/grants/delete" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::owner_role_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                        super::http::send_response(
                            &mut *stream,
                            f.status,
                            f.content_type,
                            &f.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::handle_grants_delete(&body, &actor),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/grants/enabled"
                | "/cli/skin/grants/host"
                | "/cli/skin/grants/copy-host"
                | "/cli/skin/grants/update"
                | "/cli/skin/grant-hooks/target"
                | "/cli/skin/grant-hooks/retry"
                | "/cli/skin/grant-hooks/skip"
                | "/cli/skin/grant-hooks/reconcile"
                | "/cli/skin/templates/update"
                | "/cli/skin/templates/delete"
                | "/cli/skin/templates/lines"
                | "/cli/skin/templates/lines/update"
                | "/cli/skin/templates/lines/delete"
                | "/cli/skin/templates/apply" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::owner_role_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                        super::http::send_response(
                            &mut *stream,
                            f.status,
                            f.content_type,
                            &f.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let path = p.to_string();
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::handle_access_post(&path, &body, &actor),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/templates" if is_post => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::owner_role_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                        super::http::send_response(
                            &mut *stream,
                            f.status,
                            f.content_type,
                            &f.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::handle_templates_post(&body, &actor),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/templates" => {
                    let _ = stream.read(&mut buf).await;
                    if super::http::owner_role_identity(&query, state.token.as_str()).is_none() {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_templates_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                "/cli/skin-tokens" if is_post => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin-tokens", &body, &actor, crate::skin_routes::handle_tokens_post),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin-tokens" => {
                    let _ = stream.read(&mut buf).await;
                    let (ok, _) = owner_or_scoped_hook_auth(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    );
                    if !ok {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_tokens_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                "/cli/skin-tokens/rooms" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin-tokens/rooms", &body, &actor, crate::skin_routes::handle_tokens_rooms),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin-tokens/revoke" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let (actor, agent_ws) = match owner_or_skin_manage_hook_scoped(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    ) {
                        Ok(a) => a,
                        Err(f) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            super::http::send_response(
                                &mut *stream,
                                f.status,
                                f.content_type,
                                &f.body,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::stamp_actor(
                            crate::skin_routes::agent_scoped(agent_ws.as_deref(), "/cli/skin-tokens/revoke", &body, &actor, crate::skin_routes::handle_tokens_revoke),
                            &actor,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/front-door" if is_post => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::owner_role_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                        super::http::send_response(
                            &mut *stream,
                            f.status,
                            f.content_type,
                            &f.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let daemon_port = state.port;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::handle_front_door_post(&body, &actor, daemon_port)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/front-door" => {
                    let _ = stream.read(&mut buf).await;
                    if super::http::owner_role_identity(&query, state.token.as_str()).is_none() {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_front_door_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                "/cli/skin/hydra" if is_post => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let Some(actor) =
                        super::http::owner_role_identity(&query, state.token.as_str())
                    else {
                        let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                        let f = skin_dual_auth_failure(&query, bearer_token.as_deref());
                        super::http::send_response(
                            &mut *stream,
                            f.status,
                            f.content_type,
                            &f.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    };
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::skin_routes::handle_hydra_post(&body, &actor)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/skin/hydra" => {
                    let _ = stream.read(&mut buf).await;
                    if super::http::owner_role_identity(&query, state.token.as_str()).is_none() {
                        skin_dual_auth_failure(&query, bearer_token.as_deref())
                    } else {
                        crate::rt::spawn_blocking(crate::skin_routes::handle_hydra_get)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                _ => {
                    let _ = stream.read(&mut buf).await;
                    crate::cli_response::CliResponse::not_found()
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /v1/jwks — PUBLIC (unauthenticated), same tier as /boot-status.
        // Capability envelope verify requires the verifier (e.g. Scout) to
        // fetch public keys with NO K2 secret. Gating this behind an API key
        // reintroduced "app holds a long-lived K2 credential" and broke the
        // ES256+JWKS contract (pilot finding #1, 0.40.76). Public keys only —
        // no secrets; standard OIDC/JWKS practice. Served even when the /v1
        // API surface is dark (keys remain public regardless of spawn doors).
        "/v1/jwks" => {
            let _ = stream.read(&mut buf).await;
            let r = crate::v1_capabilities::handle_v1_jwks();
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // 0.46.0 App grace: `/v1/apps/<service id>/…`, the App-scoped key's
        // door (vs-live 2 §6). Open whether or not the `/v1` surface is (an
        // App's BFF runs on every box); only an App key for that App gets
        // past the handler's uniform 404.
        p if crate::apps::app_key_routes::is_route(p) => {
            let body = if is_post {
                match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::apps::app_key_routes::body_cap(p)).await {
                    Ok(b) => b,
                    Err(_) => {
                        let r = crate::apps::app_key_routes::too_large();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let presented = bearer_token
                .clone()
                .or_else(|| super::http::extract_token(&query).map(str::to_string));
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let r = crate::rt::spawn_blocking(move || {
                crate::apps::app_key_routes::handle(&p_owned, is_post, presented.as_deref(), &body, &params)
            })
            .await
            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // GET /v1/chat/jwks — PUBLIC, the Sew chat-pass keys (S28 §8):
        // current, next, and any key being retired. Same tier as /v1/jwks:
        // served before the /v1/ gate (the /v1 API surface may be dark) and
        // during boot readiness. Creates the keyring (vault) on first use.
        // A POST is the top-level 405 (not on the POST allowlist).
        // KM13's approval key gets its own URL later
        // (`chat_pass::APPROVAL_JWKS_PATH_RESERVED`), not this one.
        "/v1/chat/jwks" => {
            let _ = stream.read(&mut buf).await;
            let r = crate::rt::spawn_blocking(crate::chat_pass::routes::handle_jwks)
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
            let cache = if r.status.starts_with("200") {
                format!("Cache-Control: {}\r\n", crate::chat_pass::JWKS_CACHE_CONTROL)
            } else {
                "Cache-Control: no-store\r\n".to_string()
            };
            super::http::send_response_with_headers(&mut *stream, r.status, r.content_type, &r.body, &cache).await;
        }
        // ── P3a (sandbox / K2-as-a-server) — the EXTERNAL `/v1/*` surface.
        //
        // DARK BY DEFAULT: with the surface gate OFF (the shipped default)
        // EVERY `/v1/*` path 404s exactly as if the routes didn't exist — the
        // whole external surface is absent and flag-off is byte-identical to
        // no surface. F3 gate split (prd-v1-api-completion §5): the surface
        // gate is `api_enabled()` = K2_API truthy OR the legacy K2_SANDBOX_API
        // (back-compat implies). The SANDBOX route families additionally
        // require `sandbox_api_enabled()` via the guard arms below; with K2_API
        // on but K2_SANDBOX_API off they return the same uniform 404 as any
        // unknown /v1 path (surface-absent — 409 stays reserved for "API on,
        // engine can't sandbox", the `can_sandbox()` check inside the
        // handlers). When ON, each route gates on `v1_principal` (owner token
        // OR a valid non-revoked API key, Bearer-preferred).
        //
        // EXCEPTION: `/v1/jwks` is handled ABOVE without auth (public keys).
        p if p.starts_with("/v1/") => {
            if !crate::misc_routes::api_enabled() {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "404 Not Found",
                    "application/json",
                    r#"{"error":"not found"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // F3: sampled ONCE per request, consulted by the sandbox-family
            // guard arms below. Auth stays FIRST (below) so an unauthenticated
            // probe can't distinguish a gated-off sandbox route (401) from any
            // other /v1 path (also 401) — no gate-state oracle.
            let sandbox_on = crate::misc_routes::sandbox_api_enabled();
            // Authenticate → V1Principal (owner token or a valid API key). The
            // Bearer header is preferred (keeps the secret out of the URL);
            // `?token=` is the fallback. None → 401.
            let principal = super::http::v1_principal(
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            let Some(principal) = principal else {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "401 Unauthorized",
                    "application/json",
                    r#"{"error":"invalid or missing API key"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            };
            let r = match p {
                "/v1/ping" => {
                    let _ = stream.read(&mut buf).await;
                    crate::misc_routes::handle_v1_ping(&principal.display_id())
                }
                // F3 gate split: with K2_API on but K2_SANDBOX_API off, the
                // `/v1/sandboxes*` family is SURFACE-ABSENT — the same uniform
                // 404 an unknown /v1 path gets, checked BEFORE any method/shape
                // handling so a stray GET can't draw a 405 oracle. (409 stays
                // reserved for "surface on, engine can't sandbox" inside the
                // handlers.)
                _ if !sandbox_on
                    && (p == "/v1/sandboxes" || p.starts_with("/v1/sandboxes/")) =>
                {
                    let _ = stream.read(&mut buf).await;
                    crate::cli_response::CliResponse::not_found()
                }
                // P3b — POST /v1/sandboxes: the public sandbox-spawn route. The
                // principal is host-resolved above; the policy-resolver inside
                // produces a host-trusted SpawnRequest (the cell/caller never
                // decides workspace/command/env/creds/identity), and the route
                // 409s if this daemon can't deliver a real microVM. POST-only.
                "/v1/sandboxes" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::v1_sandboxes::handle_v1_sandboxes(&principal, &body)
                }
                // F2 — GET /v1/sandboxes/<id>/messages?since=<seq>: drain the
                // in-cell agent's response log. GET-only (a POST to this path is
                // not POST-allowlisted, so the top-level guard 405s it before
                // here). AUTHZ is inside `handle_messages` (default-deny: the
                // requesting principal must OWN the session, else 404). The exact
                // `match p` above can't catch the `<id>` segment, so this guard
                // arm matches the prefix+suffix and parses the id + `since`.
                _ if p.starts_with("/v1/sandboxes/") && p.ends_with("/messages") => {
                    let _ = stream.read(&mut buf).await;
                    // Phase 0: sandboxes capability (shared drain is also used
                    // by host-sessions; only THIS entry point is sandbox-gated).
                    if let Err(resp) = crate::v1_sandboxes::require_sandboxes(&principal) {
                        resp
                    } else {
                        let id = p
                            .strip_prefix("/v1/sandboxes/")
                            .and_then(|s| s.strip_suffix("/messages"))
                            .unwrap_or("");
                        let since = super::http::parse_params(&path, &query)
                            .get("since")
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(0);
                        // A multi-segment / empty id is never a real session id —
                        // 404 without an ownership probe.
                        if id.is_empty() || id.contains('/') {
                            crate::cli_response::CliResponse::not_found()
                        } else {
                            crate::v1_sandboxes::handle_messages(&principal, id, since)
                        }
                    }
                }
                // ── Sandbox v2 (PRD §A) — WORKSPACE-SCOPED session front door:
                //   POST /v1/w/<ws>/sessions                    → new (or fork
                //        when body carries `fork_from`) session in <ws>
                //   POST /v1/w/<ws>/sessions/<id>               → address an
                //        existing sandbox session (message/resume intent)
                //   GET  /v1/w/<ws>/sessions/<id>/messages?since=<n> → drain
                //   GET  /v1/w/<ws>/sessions                    → list <ws>'s
                //        sandbox sessions (audit; empty in slice 1)
                //
                // Agent hire through the v1 API (0.45.6): exact paths, ahead
                // of the `/v1/w/` parser (HT7). A key without the hire scope
                // gets the uniform 404 inside the handler.
                _ if crate::hire_routes::V1_PATHS.contains(&p) => {
                    let body = if is_post {
                        match super::http::read_post_body_capped(&mut *stream, &mut buf, crate::hire_routes::MAX_BODY).await {
                            Ok(b) => b,
                            Err(refused) => {
                                let r = crate::hire_routes::too_large();
                                super::http::refuse_body_too_large(&mut *stream, &refused, r.status, r.content_type, &r.body)
                                    .await;
                                return DispatchOutcome::Done;
                            }
                        }
                    } else {
                        let _ = stream.read(&mut buf).await;
                        Vec::new()
                    };
                    let params = super::http::parse_params(&path, &query);
                    let idem = super::http::extract_header(&headers_blob, "Idempotency-Key").map(str::to_string);
                    let p_owned = p.to_string();
                    let pr = principal.clone();
                    crate::rt::spawn_blocking(move || {
                        crate::hire_routes::handle_v1(&p_owned, &pr, is_post, &body, &params, idem.as_deref())
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")))
                }
                // Hire (Julie 2): exact `POST /v1/w` — MUST run before the
                // `/v1/w/<slug>/…` parser. GET → 405 (POST-only).
                "/v1/w" => {
                    if !is_post {
                        let _ = stream.read(&mut buf).await;
                        crate::v1_hire::handle_v1_w(&principal, false, &[])
                    } else {
                        let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                        crate::v1_hire::handle_v1_w(&principal, true, &body)
                    }
                }
                // The exact `match p` above can't catch the `<ws>`/`<id>`
                // segments, so this guard arm parses them manually (mirrors the
                // `/v1/sandboxes/.../messages` guard) and branches on `is_post`.
                // Every path is behind the same default-OFF gate + `v1_principal`
                // auth resolved above; slug resolution + per-key workspace authz
                // + the canonical-off-limits guard live inside the handlers.
                _ if p.starts_with("/v1/w/") => {
                    // Segments AFTER the `/v1/w/` prefix. A trailing `/` or an
                    // empty segment yields an empty element → the shape checks
                    // below reject it (uniform 404, never a 500 / oracle).
                    let rest = p.strip_prefix("/v1/w/").unwrap_or("");
                    let segs: Vec<&str> = rest.split('/').collect();
                    match (segs.as_slice(), is_post) {
                        // F3 gate split: the workspace SANDBOX-SESSION family
                        // (`/v1/w/<ws>/sessions…`) requires K2_SANDBOX_API on
                        // top of the surface gate — when off it is surface-
                        // absent (the same uniform 404 as any unknown /v1
                        // path), checked BEFORE method/shape handling. The
                        // canonical-agent `/v1/w/<ws>/message` route below is
                        // NOT sandbox-gated: it ships with K2_API alone.
                        ([_, "sessions", ..], _) if !sandbox_on => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::not_found()
                        }
                        // POST /v1/w/<ws>/sessions — new / fork.
                        ([ws, "sessions"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_sandboxes::handle_v1_ws_new(&principal, ws, &body)
                        }
                        // GET /v1/w/<ws>/sessions — list (audit).
                        ([ws, "sessions"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::v1_sandboxes::handle_v1_ws_list(&principal, ws)
                        }
                        // POST /v1/w/<ws>/sessions/<id> — address a session.
                        ([ws, "sessions", sid], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_sandboxes::handle_v1_ws_address(&principal, ws, sid, &body)
                        }
                        // GET /v1/w/<ws>/sessions/<id>/messages?since=<n>.
                        ([ws, "sessions", sid, "messages"], false) => {
                            let _ = stream.read(&mut buf).await;
                            let since = super::http::parse_params(&path, &query)
                                .get("since")
                                .and_then(|s| s.parse::<u64>().ok())
                                .unwrap_or(0);
                            crate::v1_sandboxes::handle_v1_ws_messages(&principal, ws, sid, since)
                        }
                        // POST /v1/w/<ws>/message — message the workspace's
                        // CANONICAL agent (talk semantics: live-inject or
                        // wake+resume+inject), gated by remote-instruct opt-in +
                        // a busy/HITL guard. NOT a sandbox cell.
                        ([ws, "message"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_ws_message::handle_v1_ws_message(&principal, ws, &body)
                        }
                        // Julie 3 — POST /v1/w/<ws>/wiki/notes (write one note).
                        ([ws, "wiki", "notes"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_hire::handle_v1_wiki_notes(&principal, ws, &body)
                        }
                        ([_ws, "wiki", "notes"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        // Julie 4 — GET /v1/w/<ws>/context (layer list).
                        ([ws, "context"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::v1_hire::handle_v1_context_list(&principal, ws)
                        }
                        // POST /v1/w/<ws>/context — catalog XOR inline layer.
                        ([ws, "context"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_hire::handle_v1_context_add(&principal, ws, &body)
                        }
                        ([ws, "context", "remove"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_hire::handle_v1_context_remove(&principal, ws, &body)
                        }
                        ([_ws, "context", "remove"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        ([ws, "context", "regen"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_hire::handle_v1_context_regen(&principal, ws, &body)
                        }
                        ([_ws, "context", "regen"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        // ── F1 (prd-v1-api-completion §3) — NON-SANDBOXED
                        // HOST SESSIONS. Gated on the /v1 SURFACE gate only
                        // (K2_API / legacy implies) — deliberately NOT the
                        // sandbox-family gate: this family exists on EVERY
                        // host, sandbox-capable or not (the whole point).
                        // Responses are honestly labeled `"sandbox":"none"`.
                        // The blocking work (DB + PTY spawn + the locked
                        // injector's settle sleeps) runs on the blocking
                        // pool, mirroring the federation arms.
                        //
                        // POST /v1/w/<ws>/host-sessions — spawn (or resume
                        // with {"session": id}).
                        ([ws, "host-sessions"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            let ws = ws.to_string();
                            let principal = principal.clone();
                            crate::rt::spawn_blocking(move || {
                                crate::v1_host_sessions::handle_v1_host_new(&principal, &ws, &body)
                            })
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                        }
                        // GET /v1/w/<ws>/host-sessions — list (audit).
                        ([ws, "host-sessions"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::v1_host_sessions::handle_v1_host_list(&principal, ws)
                        }
                        // ── Spawn-queue routes (prd-host-session-spawn-queue-v1).
                        // MUST register before generic `host-sessions/<sid>` so
                        // sid ≠ "queue" (product lock 9).
                        // GET …/host-sessions/queue — list open jobs.
                        ([ws, "host-sessions", "queue"], false) => {
                            let _ = stream.read(&mut buf).await;
                            let ws = ws.to_string();
                            let principal = principal.clone();
                            crate::rt::spawn_blocking(move || {
                                crate::v1_host_sessions::handle_v1_host_queue_list(
                                    &principal, &ws,
                                )
                            })
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                        }
                        // POST …/queue is not a spawn surface → 405 (GET list only).
                        ([_ws, "host-sessions", "queue"], true) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        // GET …/host-sessions/queue/<jobId>.
                        ([ws, "host-sessions", "queue", job_id], false) => {
                            let _ = stream.read(&mut buf).await;
                            let (ws, job_id) = (ws.to_string(), job_id.to_string());
                            let principal = principal.clone();
                            crate::rt::spawn_blocking(move || {
                                crate::v1_host_sessions::handle_v1_host_queue_get(
                                    &principal, &ws, &job_id,
                                )
                            })
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                        }
                        // POST …/host-sessions/queue/<jobId>/cancel (NOT DELETE).
                        ([ws, "host-sessions", "queue", job_id, "cancel"], true) => {
                            let _body =
                                super::http::read_post_body(&mut *stream, &mut buf).await;
                            let (ws, job_id) = (ws.to_string(), job_id.to_string());
                            let principal = principal.clone();
                            crate::rt::spawn_blocking(move || {
                                crate::v1_host_sessions::handle_v1_host_queue_cancel(
                                    &principal, &ws, &job_id,
                                )
                            })
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                        }
                        // GET on cancel path → 405 POST required.
                        ([_ws, "host-sessions", "queue", _job_id, "cancel"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        // POST /v1/w/<ws>/host-sessions/<id> — message-live.
                        ([ws, "host-sessions", sid], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            let (ws, sid) = (ws.to_string(), sid.to_string());
                            let principal = principal.clone();
                            crate::rt::spawn_blocking(move || {
                                crate::v1_host_sessions::handle_v1_host_message(
                                    &principal, &ws, &sid, &body,
                                )
                            })
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                        }
                        // GET /v1/w/<ws>/host-sessions/<id> — status
                        // (started/live/phase). Bare three-segment GET — does
                        // not collide with …/messages or …/kill (four-seg).
                        ([ws, "host-sessions", sid], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::v1_host_sessions::handle_v1_host_status(&principal, ws, sid)
                        }
                        // GET /v1/w/<ws>/host-sessions/<id>/messages?since=<n>.
                        ([ws, "host-sessions", sid, "messages"], false) => {
                            let _ = stream.read(&mut buf).await;
                            let since = super::http::parse_params(&path, &query)
                                .get("since")
                                .and_then(|s| s.parse::<u64>().ok())
                                .unwrap_or(0);
                            crate::v1_host_sessions::handle_v1_host_messages(
                                &principal, ws, sid, since,
                            )
                        }
                        // POST /v1/w/<ws>/host-sessions/<id>/kill — force-stop
                        // the live PTY (integrator spend-cap). Empty body OK;
                        // drain any POST body so keep-alive clients don't stall.
                        // Must match as a four-segment arm (before the catch-all).
                        ([ws, "host-sessions", sid, "kill"], true) => {
                            let _body =
                                super::http::read_post_body(&mut *stream, &mut buf).await;
                            let (ws, sid) = (ws.to_string(), sid.to_string());
                            let principal = principal.clone();
                            crate::rt::spawn_blocking(move || {
                                crate::v1_host_sessions::handle_v1_host_kill(
                                    &principal, &ws, &sid,
                                )
                            })
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                        }
                        // D19/D20 — workspace data sidecar (create/migrate/GET
                        // status + dump, POST restore). GET on mutating
                        // routes is 405.
                        ([ws, "db"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_db::handle_v1_db_create(&principal, ws, &body)
                        }
                        ([ws, "db"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::v1_db::handle_v1_db_status(&principal, ws)
                        }
                        ([ws, "db", "migrate"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_db::handle_v1_db_migrate(&principal, ws, &body)
                        }
                        ([_ws, "db", "migrate"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        ([ws, "db", "dump"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::v1_db::handle_v1_db_dump(&principal, ws)
                        }
                        ([_ws, "db", "dump"], true) => {
                            let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        ([ws, "db", "restore"], true) => {
                            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                            crate::v1_db::handle_v1_db_restore(&principal, ws, &body)
                        }
                        ([_ws, "db", "restore"], false) => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::method_not_allowed()
                        }
                        // Anything else under `/v1/w/` (wrong shape, wrong
                        // method, extra segments) → uniform 404, drain first.
                        _ => {
                            let _ = stream.read(&mut buf).await;
                            crate::cli_response::CliResponse::not_found()
                        }
                    }
                }
                _ => {
                    let _ = stream.read(&mut buf).await;
                    crate::cli_response::CliResponse::not_found()
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // ── Remote Session Layer 0+2 — status / enable / disable / grants /
        // revoke / shell spawn. Always-on route surface (the master switch
        // is a *behavior* gate inside handlers, not a surface-absent flag):
        // - status / enable / disable / grant / grants / revoke: owner-or-admin
        //   (grant tokens must NOT enable/disable or mint/revoke)
        // - shell/spawn: token_ok OR k2rs_ grant token pre-check, then
        //   Layer 0 gate + grant validation (Stage 2: ready:false, no PTY)
        p if p.starts_with("/cli/remote-session/") => {
            let r = match p {
                "/cli/remote-session/status" => {
                    // GET, owner-or-admin. Drain then gate (same shape as
                    // /cli/api-keys/list — do not use require_owner_or_admin
                    // after a drain; it would re-drain and double-write).
                    let _ = stream.read(&mut buf).await;
                    if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        crate::rt::spawn_blocking(crate::remote_session_routes::handle_status)
                            .await
                            .unwrap_or_else(|e| {
                                crate::cli_response::CliResponse::internal_error(e)
                            })
                    }
                }
                "/cli/remote-session/grants" => {
                    // GET, owner-or-admin. List never returns token/hash.
                    let _ = stream.read(&mut buf).await;
                    if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        crate::rt::spawn_blocking(
                            crate::remote_session_routes::handle_grants_list,
                        )
                        .await
                        .unwrap_or_else(|e| {
                            crate::cli_response::CliResponse::internal_error(e)
                        })
                    }
                }
                "/cli/remote-session/enable" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    if !super::http::require_owner_or_admin(
                        &mut *stream,
                        &mut buf,
                        &query,
                        state.token.as_str(),
                    )
                    .await
                    {
                        return DispatchOutcome::Done;
                    }
                    let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(crate::remote_session_routes::handle_enable)
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/remote-session/disable" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    if !super::http::require_owner_or_admin(
                        &mut *stream,
                        &mut buf,
                        &query,
                        state.token.as_str(),
                    )
                    .await
                    {
                        return DispatchOutcome::Done;
                    }
                    let _ = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(crate::remote_session_routes::handle_disable)
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/remote-session/grant" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    if !super::http::require_owner_or_admin(
                        &mut *stream,
                        &mut buf,
                        &query,
                        state.token.as_str(),
                    )
                    .await
                    {
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let issued_by = crate::remote_session_routes::principal_label_from_query(
                        &query,
                        state.token.as_str(),
                    );
                    crate::rt::spawn_blocking(move || {
                        crate::remote_session_routes::handle_grant_create(&body, &issued_by)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/remote-session/revoke" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    if !super::http::require_owner_or_admin(
                        &mut *stream,
                        &mut buf,
                        &query,
                        state.token.as_str(),
                    )
                    .await
                    {
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::remote_session_routes::handle_revoke(&body)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/remote-session/shell/spawn" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // Prefer A: if token starts with k2rs_, accept into the
                    // handler without token_ok (grant tokens are not owner/
                    // connect sessions). Otherwise require token_ok.
                    let presented = super::http::extract_token(&query)
                        .filter(|t| !t.is_empty())
                        .map(|s| s.to_string());
                    let is_grant = presented
                        .as_deref()
                        .is_some_and(k2_core::remote_sessions::is_grant_token);
                    if !is_grant && !super::http::token_ok(&query, state.token.as_str()) {
                        let _ = stream.read(&mut buf).await;
                        super::http::send_response(
                            &mut *stream,
                            "403 Forbidden",
                            "application/json",
                            r#"{"error":"invalid or missing token"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let label = match presented.as_deref() {
                        Some(tok) => crate::remote_session_routes::principal_label_from_token(
                            tok,
                            state.token.as_str(),
                        ),
                        None => "unknown".to_string(),
                    };
                    crate::rt::spawn_blocking(move || {
                        crate::remote_session_routes::handle_shell_spawn(
                            &label,
                            presented.as_deref(),
                            &body,
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                _ => {
                    let _ = stream.read(&mut buf).await;
                    crate::cli_response::CliResponse::not_found()
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // ── Federation V1 (prd-cross-server-agent-comms) — the ONE
        // dispatcher touch for the whole `/cli/federation/*` surface.
        //
        // DARK BY DEFAULT: with K2_FEDERATION OFF (the shipped default) every
        // path here 404s exactly as if the routes didn't exist — zero behavior
        // change. Routes: pair/request (UNAUTH → creates only Pending),
        // pair/confirm (owner SAS confirm → Trusted), inbound (envelope-
        // authenticated ingress), send / peers / peer-roster (PR1 dual-auth:
        // owner-or-admin OR scoped passport), roster (peer signed challenge).
        // Auth model is DECISION-2: inbound is authenticated by the SIGNED
        // ENVELOPE (require_peer inside the handler), never a token.
        // pair/confirm/outbox/pubkey stay owner-or-admin only.
        // 0.47.2: unpair, block and unblock a paired server (owner or
        // admin; `federation_peer_revoke`). Before the federation arm, so
        // they answer while "Connect agents across servers" is off too.
        p @ (crate::federation_peer_revoke::UNPAIR_ROUTE
        | crate::federation_peer_revoke::BLOCK_ROUTE
        | crate::federation_peer_revoke::UNBLOCK_ROUTE) => {
            if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                return DispatchOutcome::Done;
            }
            let verb = crate::federation_peer_revoke::Verb::of_route(p);
            let actor = super::http::owner_or_admin_role_identity(&query, state.token.as_str());
            let body = super::http::read_post_body(&mut *stream, &mut buf).await;
            let r = match verb {
                Some(v) => crate::rt::spawn_blocking(move || crate::federation_peer_revoke::handle(v, actor.as_deref(), &body))
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e)),
                None => crate::cli_response::CliResponse::not_found(),
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        p if p.starts_with("/cli/federation/") => {
            if !k2_core::federation::enabled() {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "404 Not Found",
                    "application/json",
                    r#"{"error":"not found"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let r = match p {
                "/cli/federation/pair/request" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::federation_routes::handle_pair_request(&body)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/pair/confirm" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // Owner-or-admin gated: a remote owner/admin connect-user
                    // session may confirm peers; a Member session must NOT.
                    // Scoped passports are NOT admitted (R5 / PR1 non-goal).
                    if !super::http::require_owner_or_admin(
                        &mut *stream,
                        &mut buf,
                        &query,
                        state.token.as_str(),
                    )
                    .await
                    {
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    crate::rt::spawn_blocking(move || {
                        crate::federation_routes::handle_pair_confirm(&body)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/pair/v2/init"
                | "/cli/federation/pair/v2/respond"
                | "/cli/federation/pair/v2/reveal"
                | "/cli/federation/pair/v2/verify" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // Pairing v2 (0.45.2): every step is an owner/admin
                    // action on its own server (same gate as pair/confirm).
                    if !super::http::require_owner_or_admin(
                        &mut *stream,
                        &mut buf,
                        &query,
                        state.token.as_str(),
                    )
                    .await
                    {
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let step = p.to_string();
                    crate::rt::spawn_blocking(move || match step.as_str() {
                        "/cli/federation/pair/v2/init" => crate::federation_routes::handle_pair_v2_init(&body),
                        "/cli/federation/pair/v2/respond" => {
                            crate::federation_routes::handle_pair_v2_respond(&body)
                        }
                        "/cli/federation/pair/v2/reveal" => {
                            crate::federation_routes::handle_pair_v2_reveal(&body)
                        }
                        _ => crate::federation_routes::handle_pair_v2_verify(&body),
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/address" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // NO token gate: the notice is signed by the peer's
                    // federation key and verified against the key already
                    // pinned for its fingerprint (inside the handler). It can
                    // only move that one peer's address. Public: the body
                    // is capped (a notice is well under 1 KiB).
                    let body = match super::http::read_post_body_capped(
                        &mut *stream,
                        &mut buf,
                        k2_core::federation::address_notice::MAX_NOTICE_BYTES,
                    )
                    .await
                    {
                        Ok(b) => b,
                        Err(refused) => {
                            super::http::refuse_body_too_large(
                                &mut *stream,
                                &refused,
                                "413 Payload Too Large",
                                "application/json",
                                r#"{"error":"address notice over 8 KiB","code":"too_large"}"#,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    crate::rt::spawn_blocking(move || {
                        crate::federation_address::handle_address_notice(&body)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/inbound" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // NO token gate — the SIGNED ENVELOPE is the credential
                    // (verify against the pinned key + require_peer, all inside
                    // the handler). DECISION-2: peers are asymmetric-key
                    // principals, never token_ok/owner.
                    //
                    // H0 (prd-agent-secret-handoff-v1 H8): a public route
                    // reads a capped body. The cap fits the largest tray
                    // package (1 MiB of files, base64) with room to spare.
                    let body = match super::http::read_post_body_capped(
                        &mut *stream,
                        &mut buf,
                        crate::federation_routes::INBOUND_MAX_BYTES,
                    )
                    .await
                    {
                        Ok(b) => b,
                        Err(refused) => {
                            super::http::refuse_body_too_large(
                                &mut *stream,
                                &refused,
                                "413 Payload Too Large",
                                "application/json",
                                r#"{"error":"inbound envelope over 2 MiB","code":"too_large"}"#,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    crate::rt::spawn_blocking(move || {
                        crate::federation_routes::handle_inbound(&body)
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/vault-recipient" | "/cli/federation/vault-handoff" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // Secret handoff (prd-agent-secret-handoff-v1 §5.2):
                    // NO token gate, the signed envelope from a pinned,
                    // Trusted peer is the credential (checked in the
                    // handler, like /inbound). Capped body (H8).
                    let body = match super::http::read_post_body_capped(
                        &mut *stream,
                        &mut buf,
                        crate::federation_vault::MAX_BODY_BYTES,
                    )
                    .await
                    {
                        Ok(b) => b,
                        Err(refused) => {
                            super::http::refuse_body_too_large(
                                &mut *stream,
                                &refused,
                                "413 Payload Too Large",
                                "application/json",
                                r#"{"error":"vault handoff body over 160 KiB","code":"too_large"}"#,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    let recipient = p == "/cli/federation/vault-recipient";
                    crate::rt::spawn_blocking(move || {
                        if recipient {
                            crate::federation_vault::handle_vault_recipient(&body)
                        } else {
                            crate::federation_vault::handle_vault_handoff(&body)
                        }
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/compute-seat" | "/cli/federation/compute-share" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // Compute seats (0.46.10 C3a, vs-live V19) and sharing a
                    // node by offer (0.46.20): NO token gate, the signed
                    // envelope from a pinned, Trusted peer is the credential
                    // (checked in the handler). Capped (512 / 64 KiB).
                    let share = p == "/cli/federation/compute-share";
                    let cap = if share { crate::compute_share::MAX_FED_BODY } else { crate::compute_trust::MAX_FED_BODY };
                    let body = match super::http::read_post_body_capped(&mut *stream, &mut buf, cap).await {
                        Ok(b) => b,
                        Err(refused) => {
                            super::http::refuse_body_too_large(
                                &mut *stream,
                                &refused,
                                "413 Payload Too Large",
                                "application/json",
                                r#"{"error":"compute federation body too large","code":"too_large"}"#,
                            )
                            .await;
                            return DispatchOutcome::Done;
                        }
                    };
                    crate::rt::spawn_blocking(move || if share { crate::compute_share::handle_federation(&body) } else { crate::compute_trust::handle_federation(&body) })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/send" => {
                    if !super::http::require_post(&mut *stream, &mut buf, is_post).await {
                        return DispatchOutcome::Done;
                    }
                    // PR1 dual-auth: owner-or-admin OR scoped passport (agent
                    // verbs allowlist). Member connect-users stay barred.
                    // Principal is installed so handle_send forces
                    // from_workspace (Wave 0 PR-C binding).
                    let (auth_ok, scoped_principal) = owner_or_admin_or_scoped_hook_auth(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    );
                    if !auth_ok {
                        let _ = stream.read(&mut buf).await;
                        super::http::send_response(
                            &mut *stream,
                            "403 Forbidden",
                            "application/json",
                            r#"{"error":"invalid or missing token"}"#,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    // Blocking: seal + durable enqueue + network dial.
                    crate::rt::spawn_blocking(move || {
                        crate::caller_workspace::with_request_principal(scoped_principal, || {
                            crate::federation_routes::handle_send_route(&body)
                        })
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/roster" => {
                    // GET, peer-authenticated by a SIGNED CHALLENGE in the query
                    // (fp/ts/sig) — NOT a token (DECISION-2). Verification +
                    // require_peer(fp,"roster") live in the handler; fail-closed.
                    let _ = stream.read(&mut buf).await;
                    let params = super::http::parse_params(&path, &query);
                    let fp = params.get("fp").cloned();
                    let ts = params.get("ts").cloned();
                    let sig = params.get("sig").cloned();
                    crate::rt::spawn_blocking(move || {
                        crate::federation_routes::handle_roster(
                            fp.as_deref(),
                            ts.as_deref(),
                            sig.as_deref(),
                        )
                    })
                    .await
                    .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/pubkey" => {
                    // GET, OWNER-gated. Returns THIS daemon's federation
                    // identity (SPKI PEM + fingerprint + subdomain) so a peer
                    // can pin it during owner-driven auto-pair. Reachable
                    // whenever federation is enabled; a remote owner/admin
                    // connect-user session may read it, a Member must NOT (same
                    // owner-or-admin gate as peers).
                    let _ = stream.read(&mut buf).await;
                    if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        crate::rt::spawn_blocking(crate::federation_routes::handle_pubkey)
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                "/cli/federation/peers" => {
                    // GET, dual-auth (PR1): owner-or-admin OR scoped passport
                    // so agents can resolve peers for k2 msg <agent>@host.
                    // Member connect-users stay barred (not token_ok).
                    let _ = stream.read(&mut buf).await;
                    let (auth_ok, _) = owner_or_admin_or_scoped_hook_auth(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    );
                    if !auth_ok {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        crate::rt::spawn_blocking(crate::federation_routes::handle_peers)
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                "/cli/federation/outbox" => {
                    // GET, OWNER-or-ADMIN-gated. Truthful surface for the
                    // outbox drain: per-peer queued count + oldest age +
                    // dead-letters (`k2 fed outbox`). A Member session must
                    // NOT see queued cross-server traffic.
                    let _ = stream.read(&mut buf).await;
                    if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        crate::rt::spawn_blocking(crate::federation_outbox::handle_outbox)
                            .await
                            .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                "/cli/federation/outbox/drop" => {
                    // POST, the owner's or an Admin login's (0.47.1): take one
                    // queued message out; an agent's passport gets owner_only
                    // (the fed.outbox.drop card). federation_outbox::drop_route.
                    let body = super::http::read_post_body(&mut *stream, &mut buf).await;
                    let (q, owner) = (query.to_string(), state.token.to_string());
                    crate::rt::spawn_blocking(move || crate::federation_outbox::drop_route(&q, &owner, is_post, &body))
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                }
                "/cli/federation/peer-roster" => {
                    // GET, dual-auth (PR1): owner-or-admin OR scoped passport
                    // so agents can resolve workspace_id for federation send.
                    // Member connect-users stay barred.
                    let _ = stream.read(&mut buf).await;
                    let (auth_ok, _) = owner_or_admin_or_scoped_hook_auth(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    );
                    if !auth_ok {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        let params = super::http::parse_params(&path, &query);
                        let peer = params.get("peer").cloned().unwrap_or_default();
                        crate::rt::spawn_blocking(move || {
                            crate::federation_routes::handle_peer_roster(&peer)
                        })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                "/cli/federation/peer-rosters" => {
                    // GET (0.46.1 Connections picker), same auth as
                    // peer-roster: owner-or-admin OR scoped passport. Every
                    // trusted server in parallel, 5 s cap each, sorted.
                    let _ = stream.read(&mut buf).await;
                    let (auth_ok, _) = owner_or_admin_or_scoped_hook_auth(
                        p,
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    );
                    if !auth_ok {
                        crate::cli_response::CliResponse::forbidden()
                    } else {
                        let params = super::http::parse_params(&path, &query);
                        let peer = params.get("peer").cloned();
                        crate::rt::spawn_blocking(move || {
                            crate::federation_rosters::handle_peer_rosters(peer.as_deref())
                        })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(e))
                    }
                }
                _ => {
                    let _ = stream.read(&mut buf).await;
                    crate::cli_response::CliResponse::not_found()
                }
            };
            super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
        }
        // C21: GET /cli/mail/approvals/list is a mail_manage surface.
        // Do not keep a special owner-only-only arm — it rides the
        // general `/cli/mail/` GET extra-gate below (TCP + UDS).
        // DNS K1 — EVERY dns GET runs in spawn_blocking (blocking)
        // reqwest to the web DNS API + SQLite toggle reads). Dual auth
        // like mail: token_ok OR scoped require_hook. POSTs never reach
        // here (the is_post dns arm above matches first).
        p if p.starts_with("/cli/dns/") => {
            let _ = stream.read(&mut buf).await;
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let mut params = super::http::parse_params(&path, &query);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::cli::dispatch(&p_owned, &params)
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Custom domains / certs GET. Mutating GET paths 405 before auth
        // so agents see 405 not owner_only. List is dual-auth (owner or
        // dns_manage).
        p if crate::domain_routes::is_domains_or_certs_path(p) => {
            let _ = stream.read(&mut buf).await;
            if crate::domain_routes::is_mutating_get_path(p) {
                let r = crate::cli_response::CliResponse::method_not_allowed();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let r = auth_scope_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let mut params = super::http::parse_params(&path, &query);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::cli::dispatch(&p_owned, &params)
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // K2 Mail S11 / E1 — the unified inbox catalog. Dual-auth like
        // every other mail GET: owner/connect-user via token_ok OR a
        // scoped hook principal via require_hook. Principal is stamped
        // so the agent view resolves via proven workspace_uuid — never
        // raw client `project=` as who-you-are when a passport is present.
        // OWNER view (no principal, no project claim — ALL inboxes) is
        // owner-or-admin-only so agents never learn what exists outside
        // their own access. SQLite-only (no engine dial) but still runs
        // in spawn_blocking so with_request_principal is thread-local
        // for the handler chain (matches other mail dual-auth arms).
        p if p == "/cli/mail/inboxes" || p == "/cli/mail/capabilities" => {
            let _ = stream.read(&mut buf).await;
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let r = mail_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let mut params = super::http::parse_params(&path, &query);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            // Owner "all inboxes" view: no scoped principal and no project
            // claim. Scoped agents always take the agent view for their
            // stamped workspace (even if stamp cleared project on an
            // unresolvable principal — handler fails closed).
            let owner_all_view = scoped_principal.is_none()
                && params
                    .get("project")
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true);
            if owner_all_view
                && !super::http::token_is_owner_or_admin(&query, state.token.as_str())
            {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"ok":false,"error":{"code":"forbidden","hint":"listing every inbox requires owner/admin — present a scoped session for the agent view, or pass project=<workspace> on an owner token, or ask your human"}}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let p_owned = p.to_string();
            // OA0: a login naming the workspace lists only what it may open.
            let viewer = mail_viewer(&query, state.token.as_str(), scoped_principal.as_ref());
            let ip_hint = mail_ip_hint(ingress, stream);
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::mail::mailbox_guard::run(viewer, &p_owned, None, Some(ip_hint.as_str()), || {
                        crate::cli::dispatch(&p_owned, &params)
                    })
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // K2 Mail O4 — the OAuth-link long-poll status. Owner-or-admin
        // only (the paired `link/oauth/start` is owner-gated in the POST
        // arm; observing a link is the same owner surface). SQLite/in-
        // memory only — no engine dial, so it needs no spawn_blocking.
        p if p == "/cli/mail/link/oauth/status" => {
            let _ = stream.read(&mut buf).await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                // #34: scoped agent on owner GET → owner_only.
                let r = mail_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                let r = crate::mail_routes::owner_only_response();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            let resp = crate::rt::blocking(|| crate::cli::dispatch(p, &params));
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // K2 Mail S1 (BYO OAuth client) — the owner reads their per-provider
        // OAuth client config. Owner-or-admin only (the paired
        // oauth-config/{set,clear} POSTs are owner-gated via
        // is_owner_level_mutation; reading the config is the same owner
        // surface). Reports {source, clientId, secretSet} — NEVER the secret
        // value. Reads app_settings + the vault (small fs), no engine dial.
        p if p == "/cli/mail/oauth-config" => {
            let _ = stream.read(&mut buf).await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                // #34: scoped agent on owner GET → owner_only.
                let r = mail_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if !super::http::token_is_owner_or_admin(&query, state.token.as_str()) {
                let r = crate::mail_routes::owner_only_response();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let params = super::http::parse_params(&path, &query);
            let resp = crate::rt::blocking(|| crate::cli::dispatch(p, &params));
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // K2 Mail — EVERY mail GET runs in spawn_blocking. The handlers
        // are written blocking-style throughout (rusqlite + BLOCKING
        // reqwest): `/cli/mail/preflight` dials the public-IP services,
        // `/cli/mail/status?health=1` pings Stalwart, and
        // `/cli/mail/wait` deliberately HOLDS the request open for up
        // to 900 s (long-poll, PRD §8.2) — none may pin an async
        // runtime worker. LIVE-BOX LESSON (k2-sandbox-01, 2026-07-10):
        // this arm originally listed only the S4 read family; a real
        // `GET /cli/mail/preflight` then dropped its blocking reqwest
        // client on the async worker and panicked tokio ("Cannot drop
        // a runtime in a context where blocking is not allowed") —
        // empty reply on the wire. Blanket-matching the family is the
        // durable fix (a future mail GET can't reintroduce it). POSTs
        // never reach here (the is_post mail arm above matches first);
        // the exact-path `/cli/mail/approvals/list` arm above also
        // stays ahead of this one. Token gate + dispatch chain
        // identical to the /cli/* catch-all below.
        //
        // E2: `address/list?all=true` enumerates EVERY hosted address
        // (Settings→Email table) — owner-or-admin only, same posture as
        // the owner inboxes view. Agent self-view (`?project=` /
        // principal) rides any workspace token.
        p if p.starts_with("/cli/mail/") =>
        {
            // GET reads, plus the POST `/cli/mail/attachments` write form
            // (0.44.4). Same params shape either way.
            let request_params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                // #34: hostmail domain/server/access/… GETs deny scoped
                // agents via is_agent_verb — teach owner_only (exit 3).
                let r = mail_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let mut params = request_params;
            if let Err(r) = crate::mail_routes::mail_manage_authorized(
                p,
                super::http::token_is_owner_or_admin(&query, state.token.as_str()),
                scoped_principal.as_ref(),
            ) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            if p == "/cli/mail/address/list"
                && crate::cli::bool_param(&params, "all")
                && !super::http::token_is_owner_or_admin(&query, state.token.as_str())
            {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"ok":false,"error":{"code":"forbidden","hint":"listing every hosted address requires owner/admin — pass project=<workspace> for the agent view, or ask your human"}}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // #38: stamp_principal writes identity into `from=` (agent
            // address / workspace uuid). Mail `messages` / `wait` treat
            // `from` as an IMAP/JMAP From: filter — so a scoped agent
            // silently searched FROM "<principal>" and always got empty
            // while folder list (no from filter) still worked.
            // Capture the client filter BEFORE stamp; restore after.
            // Absent client --from → remove stamp pollution so no filter.
            //
            // H8: the same stamp writes `project=` which `domain/list`
            // uses to pick agent (verified-only) vs owner table. Capture
            // and restore so `k2 hostmail domain list` lists every domain
            // `domain check` can see.
            let client_from_filter = params
                .get("from")
                .cloned()
                .filter(|s| !s.trim().is_empty());
            let client_domain_list_project = crate::mail_routes::client_project_param(&params);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
                if p == "/cli/mail/messages" || p == "/cli/mail/wait" {
                    match client_from_filter {
                        Some(f) => {
                            params.insert("from".to_string(), f);
                        }
                        None => {
                            params.remove("from");
                        }
                    }
                }
                crate::mail_routes::restore_domain_list_audience(
                    p,
                    &mut params,
                    client_domain_list_project,
                );
            }
            let p_owned = p.to_string();
            // OA0: a login or the owner token naming a workspace is held to
            // the person-mailbox rule and logged (agents: unchanged).
            let viewer = mail_viewer(&query, state.token.as_str(), scoped_principal.as_ref());
            let message_ref = params.get("id").cloned();
            let ip_hint = mail_ip_hint(ingress, stream);
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::mail::mailbox_guard::run(viewer, &p_owned, message_ref, Some(ip_hint.as_str()), || {
                        crate::cli::dispatch(&p_owned, &params)
                    })
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Skin store GET — exact list/get/query before the db/store glob.
        // Platform `--name` is 403 even with store:read (no principal to stamp).
        // Session defers the cap until has_cap_in_room in the handler.
        p if p == "/cli/store/list" || p == "/cli/store/get" || p == "/cli/store/query" => {
            let _ = stream.read(&mut buf).await;
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let mut scoped_principal = None;
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass) if !pass.session => {
                        let r = crate::skin_routes::platform_store_forbidden();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::STORE_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::STORE_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let (auth_ok, principal) = token_or_scoped_hook_auth(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                if !auth_ok {
                    let r = sql_dual_auth_failure(p, &query, bearer_token.as_deref());
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
                scoped_principal = principal;
                None
            };
            let mut params = super::http::parse_params(&path, &query);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    match p_owned.as_str() {
                        "/cli/store/list" => {
                            crate::sql::routes::handle_store_list_gated(&params, skin_pass)
                        }
                        "/cli/store/get" => {
                            crate::sql::routes::handle_store_get_gated(&params, skin_pass)
                        }
                        _ => crate::sql::routes::handle_store_query_gated(&params, skin_pass),
                    }
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Dump-table GET — exact tables/rows before the db/store glob.
        // Platform `--name` is 403 even with store:read (no principal to stamp).
        p if p == "/cli/db/tables" || p == "/cli/db/rows" => {
            let _ = stream.read(&mut buf).await;
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let mut scoped_principal = None;
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass) if !pass.session => {
                        let r = crate::skin_routes::platform_store_forbidden();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::STORE_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::STORE_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else {
                let (auth_ok, principal) = token_or_scoped_hook_auth(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                if !auth_ok {
                    let r = sql_dual_auth_failure(p, &query, bearer_token.as_deref());
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
                scoped_principal = principal;
                None
            };
            let mut params = super::http::parse_params(&path, &query);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    if p_owned == "/cli/db/tables" {
                        crate::sql::routes::handle_dump_tables_gated(&params, skin_pass)
                    } else {
                        crate::sql::routes::handle_dump_rows_gated(&params, skin_pass)
                    }
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        p if p.starts_with("/cli/db/") || p.starts_with("/cli/store/") =>
        {
            let _ = stream.read(&mut buf).await;
            if super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) {
                if p == "/cli/db/dsn" {
                    let r = crate::skin_routes::skin_dsn_forbidden();
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
                let r = crate::cli_response::CliResponse::not_found();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let (auth_ok, scoped_principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let r = sql_dual_auth_failure(p, &query, bearer_token.as_deref());
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            if crate::sql_routes::is_sql_owner_surface(p)
                && !super::http::token_is_owner_or_admin(&query, state.token.as_str())
            {
                let r = crate::sql_routes::owner_only_response();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let mut params = super::http::parse_params(&path, &query);
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            if p == "/cli/db/dsn"
                && crate::sql_routes::query_requests_test_or_migrator(&params)
                && !super::http::token_is_owner(&query, state.token.as_str())
                && scoped_principal.is_none()
            {
                let r = crate::sql_routes::test_db_forbidden_response();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::cli::dispatch(&p_owned, &params)
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // C2 (0.40.45): dual-auth peer-gated agent comms GETs —
        // `/cli/workspace/msg` (legacy GET form), `/cli/terminal/read`
        // (`k2 read <ws>`), and `/cli/inbox/*` reads. Owner/connect-user
        // via token_ok (no principal → peer bypass); scoped via
        // require_hook (principal stamped → peer gate).
        //
        // Stage 3 remote-session: `/cli/terminal/read` ALSO accepts a
        // `k2rs_` grant token (handler enforces bind + Layer 0). Workspace
        // msg / inbox stay token_ok / scoped only.
        p if p == "/cli/workspace/msg"
            || p == "/cli/terminal/read"
            || p.starts_with("/cli/inbox/")
            || p == "/cli/thread"
            || p == "/cli/thread/latest"
            || p == "/cli/thread/activity"
            || p == crate::thread_attachments::ROUTE
            // link-preview-v1: people (owner token, Connect logins); a pass
            // or an agent passport fails token_or_scoped_hook_auth (403).
            || p == "/cli/thread/link-preview-image"
            || p == "/cli/chatter"
            || p == "/cli/chatterlog" =>
        {
            let _ = stream.read(&mut buf).await;
            // `k2 thread gb:<name>` (0.46.0): a Grok Bot's collected Thread
            // is read through the Grok Bots gate (people only, Show on),
            // never the workspace overlay path. Agents, App passes and API
            // keys get 403 `grokbots_humans_only` there.
            if p == "/cli/thread" {
                let params = super::http::parse_params(&path, &query);
                if params
                    .get("addr")
                    .is_some_and(|a| crate::grokbots_routes::is_gb_addr(a))
                {
                    let who = crate::grokbots_routes::who_from_tcp(
                        &query,
                        bearer_token.as_deref(),
                        state.token.as_str(),
                    );
                    let r = crate::rt::spawn_blocking(move || {
                        crate::grokbots_routes::thread_by_addr(who, &params)
                    })
                    .await
                    .unwrap_or_else(|e| {
                        crate::cli_response::CliResponse::internal_error(format!(
                            "worker join: {e}"
                        ))
                    });
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::KeepAlive;
                }
            }
            let is_grant = super::http::extract_token(&query)
                .is_some_and(k2_core::remote_sessions::is_grant_token);
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            // Zen Z41/Z66 previews; room-scope R5 (0.46.1): a guest or App
            // pass reads `thread/latest` for its own rooms (the handler
            // checks each addr's room and thread:read, like `GET /cli/thread`).
            // prd-daemon-activity-and-thread-working-v1 TW9: the Thread
            // strip's catch-up. 0.46.3: an App pass
            // reads the counts-only guest projection of its room's pinned
            // Chat turn (`thread.activity`); the handler checks the room,
            // `thread:read` AND `activity:read` there. Never the owner body.
            if skin_presented && (p == "/cli/chatter" || p == "/cli/chatterlog") {
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"skin tokens cannot use chatter"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            let mut bound_skin = None;
            // thread-attachments-v1: a guest opens a Thread attachment
            // with its Thread read rights here; the handler adds its file
            // rights (files:read + folder scope) per attachment.
            let (auth_ok, scoped_principal) = if skin_presented
                && (p == "/cli/thread"
                    || p == "/cli/thread/latest"
                    || p == "/cli/thread/activity"
                    || p == crate::thread_attachments::ROUTE)
            {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass)
                        if pass.dispatcher_admits_any(&[crate::skin_routes::THREAD_READ, crate::skin_routes::TICKETS_READ]) =>
                    {
                        bound_skin = Some(pass);
                        (true, None)
                    }
                    Some(_) => {
                        // thread-attachments-v1: that route's refusals carry a code
                        // (and so does the ear's catch-up, 0.46.3).
                        let r = if p == crate::thread_attachments::ROUTE || p == "/cli/thread/activity" {
                            crate::thread_attachments::cap_refused(crate::skin_routes::THREAD_READ)
                        } else {
                            crate::skin_routes::missing_cap_response(crate::skin_routes::THREAD_READ)
                        };
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if p == "/cli/terminal/read" && is_grant {
                // Grant token: enter handler; gate_remote_session_io enforces.
                (true, None)
            } else {
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str())
            };
            if !auth_ok {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let mut params = super::http::parse_params(&path, &query);
            // Inbox GETs use `project=` as the resource path — preserve
            // both keys as the same target (see #36 compose stamp bug).
            let resource_target = if p.starts_with("/cli/inbox/") {
                params
                    .get("project")
                    .or_else(|| params.get("project_path"))
                    .cloned()
                    .filter(|s| !s.trim().is_empty())
            } else {
                None
            };
            // 0.46.4 review B2 (+ round 2, item 8): the server-set identity
            // keys never come from a TCP query. `cell_session_id` comes from
            // the hook token, as the POST arm takes it; `principal_bound`
            // only from `stamp_principal`.
            params.remove("cell_session_id");
            params.remove(crate::caller_workspace::PRINCIPAL_BOUND_KEY);
            if let Some(v) = {
                let presented = bearer_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| super::http::extract_token(&query));
                presented.and_then(|t| crate::session_token::require_hook(t, p))
            } {
                params.insert("cell_session_id".to_string(), v.session_id);
            }
            if let Some(ref principal) = scoped_principal {
                crate::caller_workspace::stamp_principal(&mut params, principal);
                if let Some(t) = resource_target {
                    params.insert("project".to_string(), t.clone());
                    params.insert("project_path".to_string(), t);
                }
            }
            // 0.46.20: a login below Admin reads only a session it may use.
            if p == "/cli/terminal/read" {
                if let Some(r) = crate::session_origin::terminal_gate(p, super::http::extract_token(&query), &params) {
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                    return DispatchOutcome::Done;
                }
            }
            let p_owned = p.to_string();
            // thread-read-v1: a person's `thread/latest` rows carry their
            // own unread state (never an agent's or an app guest's).
            let read_login = if skin_presented || scoped_principal.is_some() {
                None
            } else {
                read_person_login(&query, bearer_token.as_deref(), state.token.as_str())
            };
            let resp = crate::rt::spawn_blocking(move || {
                crate::overlay_routes::with_request_skin(bound_skin, || {
                    crate::caller_workspace::with_request_principal(scoped_principal, || {
                        crate::read_routes::with_read_login(read_login, || crate::cli::dispatch(&p_owned, &params))
                    })
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Stage 3: `/cli/terminal/write` accepts owner/connect (token_ok)
        // OR a `k2rs_` grant token. Handler enforces grant binding for
        // remote-session PTYs; non-remote sessions stay owner/connect-only
        // (grant token on a non-remote id → handler 403 NO_GRANT).
        // 0.44.4: POST-only (GET → 405 centrally); `message` may ride the
        // query string or a form/JSON body.
        p if p == "/cli/terminal/write" => {
            let params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            let is_grant = super::http::extract_token(&query)
                .is_some_and(k2_core::remote_sessions::is_grant_token);
            if !is_grant && !super::http::token_ok(&query, state.token.as_str()) {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // 0.46.20: a login below Admin types only into its own sessions.
            if let Some(r) = crate::session_origin::terminal_gate(p, super::http::extract_token(&query), &params) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::cli::dispatch(&p_owned, &params)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Heartbeat schedule family — dual-auth for agent-owned verbs
        // (add/list/edit/fire/…); OS tick install + fleet-wide list stay
        // owner-only and teach `owner_only` (never opaque "invalid token")
        // when a valid scoped passport hits them. Scoped callers are
        // stamped to their own workspace so they cannot schedule into
        // another project's heartbeats.
        // App heartbeats surface (prd-app-heartbeats-surface-v1 AH4): a
        // `k2skn_` pass on an app door gets the dedicated, room-jailed arm.
        // A pass on any other heartbeat path falls through to the prefix
        // arm below, which refuses it (403) exactly as before.
        p if crate::heartbeat_app_routes::is_app_door(p)
            && super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token) =>
        {
            let raw_body = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            let pass = super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass);
            let params = super::http::parse_params(&path, &query);
            let p_owned = p.to_string();
            let method_owned = method.clone();
            let resp = crate::rt::spawn_blocking(move || {
                crate::heartbeat_app_routes::handle(&method_owned, &p_owned, &params, &raw_body, pass)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response_with_headers(
                &mut *stream,
                resp.status,
                resp.content_type,
                &resp.body,
                &crate::heartbeat_app_routes::extra_headers(&resp),
            )
            .await;
        }
        p if p.starts_with("/cli/heartbeat/") || p == "/cli/heartbeat-log" => {
            // 0.46.11: a reminder is created and changed by POST only.
            if !is_post && crate::heartbeat_routes::is_reminder_write(p) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "405 Method Not Allowed",
                    "application/json",
                    r#"{"error":"POST required"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // AH6: six writes are `both(…)` in route_policy, so an owner /
            // Connect / passport POST reaches here with a JSON body. Its
            // fields fold into the params (query wins on a clash).
            let post_body = if is_post {
                super::http::read_post_body(&mut *stream, &mut buf).await
            } else {
                let _ = stream.read(&mut buf).await;
                Vec::new()
            };
            // AH28: one actor resolver; the heartbeat routes stamp it on
            // `changed` rows and manual fires (AH18).
            let actor =
                super::http::actor_label(&query, state.token.as_str(), bearer_token.as_deref());
            if crate::session_token::is_agent_verb(p) {
                let (auth_ok, scoped_principal) = token_or_scoped_hook_auth(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                );
                if !auth_ok {
                    let r = crate::cli::CliResponse::forbidden();
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
                let mut params = super::http::parse_params(&path, &query);
                crate::heartbeat_app_routes::fold_json_body(&mut params, &post_body);
                // 0.46.6: identity keys are the server's, never the
                // request's (query or folded body). A passport also carries
                // its session, so a K2 shell tab (a person) is told apart
                // from an agent (`heartbeat_other`), as on the cell socket.
                crate::caller_workspace::strip_request_stamps(&mut params);
                if let Some(ref principal) = scoped_principal {
                    let presented = presented_bearer(&query, bearer_token.as_deref());
                    if let Some(v) = crate::session_token::require_hook(presented, p) {
                        params.insert(crate::caller_workspace::CELL_SESSION_KEY.to_string(), v.session_id);
                    }
                    // Its own `project=` claim survives the stamp (heartbeat
                    // pause / resume refuses another workspace named so).
                    crate::caller_workspace::keep_client_project(&mut params);
                    crate::caller_workspace::stamp_principal(&mut params, principal);
                }
                let p_owned = p.to_string();
                let ingress_label = ingress.as_str().to_string();
                let resp = crate::rt::spawn_blocking(move || {
                    crate::caller_workspace::with_request_principal(scoped_principal, || {
                        crate::heartbeat_routes::with_request_actor(actor, || {
                            crate::heartbeat_other::with_ingress(&ingress_label, || {
                                crate::cli::dispatch(&p_owned, &params)
                            })
                        })
                    })
                })
                .await
                .unwrap_or_else(|e| {
                    crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
                });
                super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                    .await;
            } else {
                // Owner-only heartbeat surfaces (install-launchd, list-all, …).
                if !super::http::token_ok(&query, state.token.as_str()) {
                    let r = auth_scope_failure(p, &query, bearer_token.as_deref());
                    super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                        .await;
                    return DispatchOutcome::Done;
                }
                let mut params = super::http::parse_params(&path, &query);
                crate::heartbeat_app_routes::fold_json_body(&mut params, &post_body);
                let resp = crate::rt::blocking(|| {
                    crate::heartbeat_routes::with_request_actor(actor, || crate::cli::dispatch(p, &params))
                });
                super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                    .await;
            }
        }
        // C1 (0.40.45) — `/cli/connections` dual-auth (owner/connect-user
        // OR scoped agent hook). Mutate (add/remove) is further gated:
        // owner-or-admin always; agents need agents_can_create_connections.
        // List is free for any authenticated principal. Stamps
        // actor_privileged server-side — never trust the client.
        p if p == "/cli/connections" => {
            // 0.44.4: add/remove come as POST (GET `action=add|remove` is
            // refused centrally); fold a form/JSON body into the params.
            let request_params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            let (auth_ok, scoped_principal) = token_or_scoped_hook_auth(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            if !auth_ok {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body)
                    .await;
                return DispatchOutcome::Done;
            }
            let mut params = request_params;
            // Never trust a query/body stamp (verification 0.46.4: a Member
            // sent `principal_bound=1&project_id=…` and was read as an
            // agent): only a validated passport sets it, below.
            crate::caller_workspace::strip_request_stamps(&mut params);
            // Scoped agent principal is never privileged for mutate.
            let privileged = scoped_principal.is_none()
                && super::http::token_is_owner_or_admin(&query, state.token.as_str());
            params.insert(
                "actor_privileged".to_string(),
                if privileged {
                    "1".to_string()
                } else {
                    "0".to_string()
                },
            );
            if let Some(ref principal) = scoped_principal {
                // Its own `project=` claim survives the stamp (as on the cell
                // socket): an add for an agent it hired under its hire switch
                // is made there (0.47.1, `hire_placement::connections_source`),
                // an add or remove for any workspace it hired is that
                // workspace's under its own add-connections switch, and any
                // other is refused, never made its own (0.47.5,
                // `misc_routes::connections_hire_target`).
                crate::caller_workspace::keep_client_project(&mut params);
                crate::caller_workspace::stamp_principal(&mut params, principal);
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || {
                crate::caller_workspace::with_request_principal(scoped_principal, || {
                    crate::cli::dispatch(&p_owned, &params)
                })
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // prd-app-caps-0464-v1 AC16/AC17 (0.46.4): `files.downloads` /
        // `files.download`, an App guest's doors (`fs_download`). A pass
        // needs `files:download` (a platform pass at the pass level, as the
        // read arm checks files:read); the owner token and Connect logins
        // get a usage 400 (they have no download entries); anyone else the
        // usual 403.
        p if p == "/cli/fs/downloads" || p == "/cli/fs/download" => {
            let _ = stream.read(&mut buf).await;
            let skin_presented = super::http::extract_token(&query).is_some_and(k2_core::skin::is_skin_token);
            let resp = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass) {
                    Some(pass) if pass.dispatcher_admits_cap(k2_core::skin::CAP_FILES_DOWNLOAD) => {
                        let params = super::http::parse_params(&path, &query);
                        let list = p == crate::fs_download::ROUTE_LIST;
                        crate::rt::spawn_blocking(move || {
                            if list {
                                crate::fs_download::handle_list(&params, &pass)
                            } else {
                                crate::fs_download::handle_get(&params, &pass)
                            }
                        })
                        .await
                        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")))
                    }
                    Some(_) => crate::skin_routes::missing_cap_response(k2_core::skin::CAP_FILES_DOWNLOAD),
                    None => crate::skin_routes::revoked_skin_response(),
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                crate::fs_download::not_a_guest()
            } else {
                crate::cli::CliResponse::forbidden()
            };
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        // Skin files GET — dedicated arms before the catchall. Do not fall
        // through to host-wide `validate_path`. Owner/Connect unchanged
        // (no `workspace=` required).
        p if p == "/cli/fs/read-dir"
            || p == "/cli/fs/read-file"
            || p == "/cli/fs/read-binary"
            || p == "/cli/fs/read-range"
            || p == "/cli/fs/stat" =>
        {
            let _ = stream.read(&mut buf).await;
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::FILES_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let r = crate::skin_routes::missing_cap_response(crate::skin_routes::FILES_READ);
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            let path_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || match path_owned.as_str() {
                "/cli/fs/read-dir" => crate::fs_routes::handle_read_dir_gated(&params, skin_pass),
                "/cli/fs/read-file" => crate::fs_routes::handle_read_file_gated(&params, skin_pass),
                "/cli/fs/read-binary" => crate::fs_routes::handle_read_binary_gated(&params, skin_pass),
                "/cli/fs/stat" => crate::fs_routes::handle_stat_gated(&params, skin_pass),
                _ => crate::fs_routes::handle_read_range_gated(&params, skin_pass),
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // GET /cli/feedback/waiting-count[?me=1] — the Tickets badge.
        // Same door as the catchall it used to ride (`token_ok`: owner
        // token or a Connect-user session; app passes never). Claimed here
        // because `me=1` needs the caller: owner token (or an owner-linked
        // Connect login) → `owner` + display name + every owner-linked
        // account, any other session → its username (`my_assignee_names`,
        // the same list whoami returns as `ticketMe`). The scope comes
        // from the token, never from a client-sent name. Feature key
        // `tickets-badge-me` says this daemon honours `me=1`.
        p if p == "/cli/feedback/waiting-count" => {
            let params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let me = if crate::cli::bool_param(&params, "me") {
                let tok = super::http::extract_token(&query).unwrap_or("");
                let owner = super::http::ct_eq_token(tok, state.token.as_str());
                let username = if owner {
                    None
                } else {
                    k2_core::connect_users::validate_session(tok)
                };
                Some((owner, username))
            } else {
                None
            };
            // The daemon's own notices count for whoever list-all shows them to.
            let sees_notices = super::http::token_is_owner_or_admin(&query, state.token.as_str());
            let resp = crate::rt::spawn_blocking(move || {
                let names = me.map(|(owner, username)| {
                    crate::feedback_routes::my_assignee_names_now(owner, username.as_deref())
                });
                crate::feedback_routes::handle_waiting_count(names, sees_notices)
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // GET /cli/feedback/list-all[?me=1] — every ticket on the host. Claimed
        // here (it rode the catchall) because K2's own notices (disk,
        // Apps) are the Owner's and Admins': a Member login's list leaves
        // them out (smoke r6). Same door as before: `token_ok`, app
        // passes never (pass_gate's never-list).
        // `me=1` (feature `tickets-list-me`): only tickets assigned to the
        // caller, whose names come from the TOKEN exactly as the badge
        // arm above works them out (`my_assignee_names`). No request
        // parameter names "me".
        p if p == "/cli/feedback/list-all" => {
            let params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let sees_notices = super::http::token_is_owner_or_admin(&query, state.token.as_str());
            let me = if crate::cli::bool_param(&params, "me") {
                let tok = super::http::extract_token(&query).unwrap_or("");
                let owner = super::http::ct_eq_token(tok, state.token.as_str());
                let username = if owner {
                    None
                } else {
                    k2_core::connect_users::validate_session(tok)
                };
                Some((owner, username))
            } else {
                None
            };
            let resp = crate::rt::spawn_blocking(move || {
                let names = me.map(|(owner, username)| {
                    crate::feedback_routes::my_assignee_names_now(owner, username.as_deref())
                });
                crate::feedback_routes::handle_list_all_scoped(&params, sees_notices, names.as_deref())
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Skin tickets GET — dedicated arms before the catchall. Do not
        // fall through to owner 404 `not_found`. waiting-count stays off
        // this door (its own `token_ok` arm above). 0.46.6: the ticket
        // attachment door (`ticket-attachments-v1`) shares the gate: an App
        // pass needs tickets:read (the handler checks the ticket's room and
        // then the pass's own file rights); a Member login never reaches
        // K2's own notices. POST is 405 (route policy `get` row).
        p if p == "/cli/feedback/list"
            || p == "/cli/feedback/show"
            || p == crate::ticket_attachments::ROUTE =>
        {
            let _ = stream.read(&mut buf).await;
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::TICKETS_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::TICKETS_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            let is_list = p == "/cli/feedback/list";
            let is_attachment = p == crate::ticket_attachments::ROUTE;
            // K2's own notices are the Owner's and Admins' (smoke r6).
            let sees_notices = super::http::token_is_owner_or_admin(&query, state.token.as_str());
            let resp = crate::rt::spawn_blocking(move || {
                if is_attachment {
                    let caller = match skin_pass {
                        Some(pass) => crate::ticket_attachments::DoorCaller::Pass(pass),
                        None => crate::ticket_attachments::DoorCaller::Person { sees_notices },
                    };
                    crate::ticket_attachments::handle_get(&params, &caller)
                } else if is_list {
                    crate::feedback_routes::handle_list_gated_as(&params, skin_pass, sees_notices)
                } else {
                    crate::feedback_routes::handle_show_gated_as(&params, skin_pass, sees_notices)
                }
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Skin wiki GET — dedicated arms before the catchall. Do not
        // fall through to owner fleet `scope=` / glob. seed/serve/chat
        // /status stay off this door (catchall / owner glob).
        p if p == "/cli/wiki/index" || p == "/cli/wiki/note" => {
            let _ = stream.read(&mut buf).await;
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::WIKI_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::WIKI_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            };
            let params = super::http::parse_params(&path, &query);
            let is_index = p == "/cli/wiki/index";
            let resp = crate::rt::spawn_blocking(move || {
                if is_index {
                    crate::wiki_routes::handle_index_gated(&params, skin_pass)
                } else {
                    crate::wiki_routes::handle_note_gated(&params, skin_pass)
                }
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // Skin workspace-resources GET. Ahead of the `/cli/` catchall,
        // which is `token_ok` and never accepts `k2skn_`. Owner list
        // stays `handle_list` (absolute paths).
        p if p == "/cli/workspace/resources" => {
            let _ = stream.read(&mut buf).await;
            let skin_presented = super::http::extract_token(&query)
                .is_some_and(k2_core::skin::is_skin_token);
            let mut resources_passport: Option<crate::sidecar_routes::Caller> = None;
            let skin_pass = if skin_presented {
                match super::http::extract_token(&query).and_then(crate::apps::gateway::resolve_pass)
                {
                    Some(pass)
                        if pass.dispatcher_admits_cap(crate::skin_routes::FILES_READ) =>
                    {
                        Some(pass)
                    }
                    Some(_) => {
                        let r = crate::skin_routes::missing_cap_response(
                            crate::skin_routes::FILES_READ,
                        );
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                    None => {
                        let r = crate::skin_routes::revoked_skin_response();
                        super::http::send_response(
                            &mut *stream,
                            r.status,
                            r.content_type,
                            &r.body,
                        )
                        .await;
                        return DispatchOutcome::Done;
                    }
                }
            } else if super::http::token_ok(&query, state.token.as_str()) {
                None
            } else {
                // 0.47.0: an agent's (or a K2 shell tab's) passport lists
                // its OWN workspace's resources (`handle_passport`).
                match crate::sidecar_routes::caller_from_tcp(
                    p,
                    &query,
                    bearer_token.as_deref(),
                    state.token.as_str(),
                ) {
                    c @ (crate::sidecar_routes::Caller::Agent(_)
                    | crate::sidecar_routes::Caller::Shell { .. }) => {
                        resources_passport = Some(c);
                        None
                    }
                    _ => {
                        let r = crate::cli::CliResponse::forbidden();
                        super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                        return DispatchOutcome::Done;
                    }
                }
            };
            let params = super::http::parse_params(&path, &query);
            let resp = crate::rt::spawn_blocking(move || match resources_passport {
                Some(caller) => crate::workspace_resources_routes::handle_passport(
                    crate::workspace_resources_routes::LIST,
                    is_post,
                    &params,
                    &caller,
                ),
                None => crate::workspace_resources_routes::handle_list_gated(&params, skin_pass),
            })
            .await
            .unwrap_or_else(|e| {
                crate::cli_response::CliResponse::internal_error(format!("worker join: {e}"))
            });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body)
                .await;
        }
        // K2 projects reads (list/show/messages/resources/html-docs/icon):
        // owner / Connect login (token_ok) OR an agent passport (0.45.6:
        // `k2 project` sends the session passport inside a K2 terminal,
        // so the "Manage K2 projects" switch applies to its mutations;
        // reads stay open to agents whatever the switch says, except the
        // chat itself: member projects only, 0.46.2).
        p if !is_post && p.starts_with("/cli/project-group/") => {
            let params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            let (auth_ok, principal) =
                token_or_scoped_hook_auth(p, &query, bearer_token.as_deref(), state.token.as_str());
            if !auth_ok {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // 0.46.2: an agent passport reads only the
            // chats of projects its workspace is a member of.
            let caller = crate::sidecar_routes::caller_from_tcp(
                p,
                &query,
                bearer_token.as_deref(),
                state.token.as_str(),
            );
            if let Some(r) = crate::project_group_routes::chat_read_refusal(p, &params, &caller) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // thread-read-v1: a person's project list carries their own
            // unread state; an agent passport's does not.
            let read_login = if principal.is_some() {
                None
            } else {
                read_person_login(&query, bearer_token.as_deref(), state.token.as_str())
            };
            let resp = crate::rt::blocking(|| crate::read_routes::with_read_login(read_login, || crate::cli::dispatch(p, &params)));
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        // Unified /cli/* dispatch. Auth + param validation +
        // per-route handler all live in `crate::cli::dispatch`; main.rs
        // just translates the CliResponse into bytes.
        // Changes tab v1: git reads (status, both-sides diff of up to
        // 10 MB a side) run on the blocking pool, never an async worker.
        // Same token gate as the catch-all below (owner token or a Connect
        // login; app passes and API keys are refused).
        p if !is_post && p.starts_with("/cli/git/") => {
            let params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            if !super::http::token_ok(&query, state.token.as_str()) {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let p_owned = p.to_string();
            let resp = crate::rt::spawn_blocking(move || crate::cli::dispatch(&p_owned, &params))
                .await
                .unwrap_or_else(|e| crate::cli_response::CliResponse {
                    status: "500 Internal Server Error",
                    content_type: "application/json",
                    body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
                });
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        p if p.starts_with("/cli/") => {
            // 0.44.4: formerly GET-shaped verbs arrive here as POST; read
            // the whole body (keep-alive framing) and fold a form/JSON body
            // into the params (query wins).
            let params =
                super::http::read_request_params(&mut *stream, &mut buf, is_post, &path, &query)
                    .await;
            // Accept the owner daemon token OR a valid connect-user session
            // (token_ok) — matching every other /cli route. Owner-only routes
            // (users/*, tunnel/*) are gated with require_owner ABOVE this
            // catchall, so a connect-user session reaching here is the
            // intended "general daemon access" (read workspaces/files/git/…).
            // Was `req_token != *state.token` (owner-only), which silently
            // refused remote connect-users every data read over the tunnel —
            // so a connected client showed stale local workspaces.
            if !super::http::token_ok(&query, state.token.as_str()) {
                let r = crate::cli::CliResponse::forbidden();
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // 0.46.20: the person floor for shells (`session_origin`): a login
            // below Admin starts only an agent CLI through the spawn doors,
            // and reads, describes and lists only sessions it may use.
            if let Some(r) = crate::session_origin::terminal_gate(p, super::http::extract_token(&query), &params) {
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            let opener = matches!(p, "/cli/terminal/spawn" | "/cli/terminal/spawn-background")
                .then(|| crate::session_origin::opener_of(super::http::extract_token(&query), state.token.as_str()))
                .flatten();
            // Off the async worker (speed pass P1): a handler waiting on the
            // database lock must not park every worker and stall the accept
            // loop and every socket.
            let resp = crate::rt::blocking(|| crate::cli::dispatch(p, &params));
            // A terminal spawn always starts a new session (its own slot key).
            crate::session_origin::note_person_spawn(resp.status, &resp.body, opener.as_deref(), crate::session_origin::Door::TerminalSpawn, true);
            let resp = crate::session_origin::filter_listing(p, super::http::extract_token(&query), resp);
            super::http::send_response(&mut *stream, resp.status, resp.content_type, &resp.body).await;
        }
        "/events" => {
            // prd-voice-chat-only-members-v1 §5.2/V4: a Voice & Chat only
            // login is refused BEFORE the upgrade with 403 role_required
            // (never the stale-session text below, which starts a re-login
            // loop). Its 5 s re-check (`token_still_valid`, Member and up)
            // closes a socket whose login was moved to the role.
            if let Some(r) = super::route_policy::refuse_voice_chat_login(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            // Token check BEFORE the upgrade so unauthenticated clients
            // see an HTTP 403 instead of a dangling WS close.
            if !super::http::token_ok(&query, state.token.as_str()) {
                let _ = stream.read(&mut buf).await;
                super::http::send_response(
                    &mut *stream,
                    "403 Forbidden",
                    "application/json",
                    r#"{"error":"invalid or missing token"}"#,
                )
                .await;
                return DispatchOutcome::Done;
            }
            // Hand off to tokio-tungstenite; the handshake is still
            // unread in the stream buffer. Plumb the authorizing token
            // (already validated above) + owner token through for the 5s
            // re-auth heartbeat (Part 1a). `extract_token` returns the
            // raw `?token=` value the upgrade was authorized with.
            let token = super::http::extract_token(&query)
                .unwrap_or_default()
                .to_string();
            // 0.46.3: the desktop app names itself (`client=desktop-app`,
            // owner token): only its subscription means "the app runs"
            // for a bundled-app update trigger.
            let desktop_app = crate::events::is_desktop_app_subscription(
                &query,
                super::http::token_is_owner(&query, state.token.as_str()),
            );
            crate::events::serve_events_connection(
                stream,
                state.event_tx.clone(),
                token,
                state.token.to_string(),
                desktop_app,
            )
            .await;
            return DispatchOutcome::Done;
        }
        _ => {
            let _ = stream.read(&mut buf).await;
            super::http::send_response(&mut *stream, "404 Not Found", "text/plain", "not found\n").await;
        }
    }

    // 0.39.7: keep-alive default. Every non-WS arm above ends by
    // calling `send_response`; if the request didn't request close,
    // loop and serve another request on the same socket. WS arms,
    // auth failures, and other error paths short-circuit with explicit
    // `return DispatchOutcome::Done` above so they never reach here.
    if client_wants_close {
        DispatchOutcome::Done
    } else {
        DispatchOutcome::KeepAlive
    }
}

// ─────────────────────────────────────────────────────────────────────
// Dispatch sub-helpers
// ─────────────────────────────────────────────────────────────────────

/// Dispatch a Phase 2 Unit 6 POST request body to the right
/// per-domain handler. Path matching is exact — unknown paths fall
/// through to a 404 so the renderer surfaces "route not found"
/// instead of a silent success.
fn dispatch_unit6_post(path: &str, body: &[u8], caller: &crate::sandbox_chat_routes::ReopenCaller) -> crate::cli::CliResponse {
    match path {
        // Filesystem
        "/cli/fs/search-tree" => crate::fs_routes::handle_search_tree(body),
        "/cli/fs/resolve-links" => crate::fs_routes::handle_resolve_links(body),
        "/cli/fs/write-file" => crate::fs_routes::handle_write_file(body),
        "/cli/fs/move" => crate::fs_routes::handle_move(body),
        "/cli/fs/copy" => crate::fs_routes::handle_copy(body),
        "/cli/fs/delete" => crate::fs_routes::handle_delete(body),
        "/cli/fs/rename" => crate::fs_routes::handle_rename(body),
        "/cli/fs/create" => crate::fs_routes::handle_create(body),
        "/cli/fs/untitled-name" => crate::fs_routes::handle_untitled_name(body),
        "/cli/fs/create-untitled" => crate::fs_routes::handle_create_untitled(body),
        "/cli/fs/duplicate" => crate::fs_routes::handle_duplicate(body),
        "/cli/fs/open-finder" => crate::fs_routes::handle_open_finder(body),
        "/cli/fs/open-external" => crate::fs_routes::handle_open_external(body),
        // Chat history (state-mutating)
        "/cli/chat/rename" => crate::chat_routes::handle_rename(body),
        "/cli/chat/toggle-pin" => crate::chat_routes::handle_toggle_pin(body),
        "/cli/chat/archive" => crate::chat_routes::handle_archive(body),
        "/cli/chat/restore" => crate::chat_routes::handle_restore(body),
        "/cli/chat/release-names" => crate::chat_routes::handle_release_names(true, body),
        "/cli/sandbox/reopen" => crate::sandbox_chat_routes::handle_sandbox_reopen(body, caller),
        "/cli/chat/migrate-ide" => crate::chat_routes::handle_migrate_ide(body),
        // Read-only seed. `is_post` is true on this arm; the handler
        // still rejects a non-POST so a stray call cannot build a seed.
        "/cli/chat/continue-seed" => crate::chat_routes::handle_continue_seed(true, body),
        // Themes
        "/cli/themes/create-template" => crate::themes_routes::handle_create_template(body),
        "/cli/themes/delete" => crate::themes_routes::handle_delete(body),
        // Skill layers
        "/cli/skill-layers/create" => crate::skill_layers_routes::handle_create(body),
        "/cli/skill-layers/delete" => crate::skill_layers_routes::handle_delete(body),
        // Review checklist
        "/cli/review-checklist/write" => crate::review_checklist_routes::handle_write(body),
        "/cli/review-checklist/toggle" => crate::review_checklist_routes::handle_toggle(body),
        "/cli/review-checklist/init" => crate::review_checklist_routes::handle_init(body),
        _ => crate::cli::CliResponse::not_found(),
    }
}

// ─────────────────────────────────────────────────────────────────────

/// Wave 0 / DNS K1 — dual auth for mail + dns families: owner/connect-user
/// via `token_ok`, OR a scoped hook principal via `require_hook` (path must
/// be on the agent-verb allowlist).
/// Label-ownership caller tier (AR6): an agent passport is always
/// `Agent`; the owner token or an Owner/Admin login is `Manager` (may
/// see who holds a label and transfer it, audited); anything else —
/// a Member login — is `Member`.
fn label_caller_for(
    scoped: bool,
    query: &str,
    owner_token: &str,
) -> crate::label_owner::Caller {
    use crate::label_owner::Caller;
    if scoped {
        return Caller::Agent;
    }
    if super::http::token_is_owner_or_admin(query, owner_token) {
        let actor = super::http::actor_label(query, owner_token, None)
            .unwrap_or_else(|| "owner-or-admin".to_string());
        return Caller::Manager { actor };
    }
    Caller::Member
}

/// OA0: who a mail call is from when it carries no agent passport — the
/// owner token or a Connect login (local or through the tunnel). `None`
/// for a passport (agents keep their own rules). An authenticated caller
/// that is neither is held to a Member's rule ([`Viewer::Unknown`]).
///
/// [`Viewer::Unknown`]: crate::mail::mailbox_guard::Viewer::Unknown
fn mail_viewer(
    query: &str,
    owner_token: &str,
    scoped: Option<&crate::session_token::HookPrincipal>,
) -> Option<crate::mail::mailbox_guard::Viewer> {
    use crate::mail::mailbox_guard::Viewer;
    if scoped.is_some() {
        return None;
    }
    if super::http::token_is_owner(query, owner_token) {
        return Some(Viewer::OwnerToken);
    }
    // The role is read fresh from the user store, never the session's copy.
    let login = super::http::extract_token(query)
        .filter(|t| !t.is_empty())
        .and_then(k2_core::connect_users::validate_session)
        .and_then(|u| k2_core::connect_users::role_for_user(&u).map(|r| (u, r)));
    Some(match login {
        Some((username, role)) => Viewer::Login { username, role },
        None => Viewer::Unknown,
    })
}

/// OA0: where a mail call came in, for the access log ("tunnel 203.0.113.5").
fn mail_ip_hint(ingress: Ingress, stream: &tokio::net::TcpStream) -> String {
    let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
    format!("{} {ip}", ingress.as_str())
}

/// A person's login below Admin on a write whose people floor is Admin
/// (0.46.20): 403 `role_required`, the route table's own answer, kept here
/// behind the table row. `None` for the owner token, an Owner or Admin
/// login, and a credential that is not a login (its own gate decides).
fn login_below_admin(query: &str, owner_token: &str) -> Option<crate::cli_response::CliResponse> {
    let role = super::http::actor_role(query, owner_token)?;
    if k2_core::connect_users::can_manage_users(role) {
        return None;
    }
    Some(super::route_policy::role_required(super::route_policy::Floor::Admin, role))
}

fn token_or_scoped_hook_auth(
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> (bool, Option<crate::session_token::HookPrincipal>) {
    if super::http::token_ok(query, owner_token) {
        return (true, None);
    }
    scoped_hook_auth(path, query, bearer)
}

/// Skin roster GET dual-auth: **owner-role** (owner token or Owner-ROLE
/// connect session) OR a scoped passport on an agent-verb path. Stricter
/// than [`token_or_scoped_hook_auth`] — Admin/Member sessions do NOT pass
/// (existing `skin_mint_is_owner_tier_admin_member_403` GET list 403).
fn owner_or_scoped_hook_auth(
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> (bool, Option<crate::session_token::HookPrincipal>) {
    if super::http::owner_role_identity(query, owner_token).is_some() {
        return (true, None);
    }
    scoped_hook_auth(path, query, bearer)
}

/// Skin Access **manage** mutation gate (P17). Owner-ROLE always Ok.
/// Else `require_hook(path)` (exact agent-verb paths — not leftover).
/// Workspace is resolved from the principal UUID → path; the column
/// `agents_can_manage_skin` is consulted for that path only. Hook + OFF
/// → teaching `owner_only` with the Agent-tab sentence. Missing/garbage
/// → classic forbidden via [`skin_dual_auth_failure`].
///
/// Also returns the agent's workspace (`projects.id`) when the caller is an
/// agent passport (`None`: the owner, an Owner login), for
/// `skin_routes::agent_scoped`.
fn owner_or_skin_manage_hook_scoped(
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> Result<(String, Option<String>), crate::cli_response::CliResponse> {
    if let Some(actor) = super::http::owner_role_identity(query, owner_token) {
        return Ok((actor, None));
    }
    let presented = presented_bearer(query, bearer);
    let Some(validated) = crate::session_token::require_hook(presented, path) else {
        return Err(skin_dual_auth_failure(query, bearer));
    };
    let ws_path = crate::workspace_msg::resolve_workspace(&validated.principal.workspace_uuid);
    // An agent's App-user management (`skin_routes::is_app_user_route`)
    // has its own gate, in one place: "Let this agent manage its Apps'
    // users" (`apps.manage-users`, 0225). Everything else here rides the
    // skin-manage switch ("Build and run Apps").
    let users = crate::skin_routes::is_app_user_route(path);
    let allowed = ws_path.as_deref().is_some_and(|p| {
        if users {
            crate::skin_routes::agent_may_manage_app_users(p)
        } else {
            k2_core::workspace::settings::agents_can_manage_skin_for_path(p)
        }
    });
    if allowed {
        return Ok((
            crate::skin_routes::skin_manage_actor_label(&validated.principal),
            Some(validated.principal.workspace_uuid.trim().to_string()),
        ));
    }
    if users {
        return Err(crate::skin_routes::app_users_off_response());
    }
    Err(crate::skin_routes::owner_only_manage_response())
}

/// [`owner_or_skin_manage_hook_scoped`] that also admits an **Admin**
/// login (0.46.6): an App user's password set and unlock. The handlers
/// keep box logins the owner's (`skin_routes::owner_or_admin_for`).
fn owner_admin_or_app_users_hook_scoped(
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> Result<(String, Option<String>), crate::cli_response::CliResponse> {
    if let Some(actor) = super::http::owner_or_admin_role_identity(query, owner_token) {
        return Ok((actor, None));
    }
    owner_or_skin_manage_hook_scoped(path, query, bearer, owner_token)
}

/// PR1 federation dual-auth: **owner-or-admin** OR a scoped passport on an
/// agent-verb path. Stricter than [`token_or_scoped_hook_auth`] — Member
/// connect-user sessions do NOT pass (pair/peers/send historically barred
/// Members; passport path is the agent restoration, not a Member widen).
fn owner_or_admin_or_scoped_hook_auth(
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> (bool, Option<crate::session_token::HookPrincipal>) {
    if super::http::token_is_owner_or_admin(query, owner_token) {
        return (true, None);
    }
    scoped_hook_auth(path, query, bearer)
}

/// Shared scoped-passport arm of dual-auth helpers: Bearer header or
/// `?token=` must pass [`session_token::require_hook`] for `path`.
fn scoped_hook_auth(
    path: &str,
    query: &str,
    bearer: Option<&str>,
) -> (bool, Option<crate::session_token::HookPrincipal>) {
    let presented = bearer
        .filter(|s| !s.is_empty())
        .or_else(|| super::http::extract_token(query))
        .unwrap_or("");
    if presented.is_empty() {
        return (false, None);
    }
    match crate::session_token::require_hook(presented, path) {
        Some(v) => (true, Some(v.principal)),
        None => (false, None),
    }
}

/// #34: when dual-auth fails on a mail route, distinguish a **valid
/// scoped agent passport on an owner surface** (teaching `owner_only`)
/// from a missing/bogus credential (`Invalid or missing auth token`).
fn sql_dual_auth_failure(
    path: &str,
    query: &str,
    bearer: Option<&str>,
) -> crate::cli_response::CliResponse {
    let presented = presented_bearer(query, bearer);
    if !presented.is_empty()
        && crate::session_token::validate_hook(presented).is_some()
        && crate::sql_routes::is_sql_owner_surface(path)
    {
        return crate::sql_routes::owner_only_response();
    }
    crate::cli_response::CliResponse::forbidden()
}

/// Skin mutations / front-door: a **valid scoped agent passport** gets
/// teaching `owner_only` (exit 3) instead of the opaque invalid-token
/// string. Missing/garbage credentials stay classic forbidden.
fn skin_dual_auth_failure(
    query: &str,
    bearer: Option<&str>,
) -> crate::cli_response::CliResponse {
    let presented = presented_bearer(query, bearer);
    if !presented.is_empty() && crate::session_token::validate_hook(presented).is_some() {
        return crate::skin_routes::owner_only_response();
    }
    crate::cli_response::CliResponse::forbidden()
}

fn mail_dual_auth_failure(
    path: &str,
    query: &str,
    bearer: Option<&str>,
) -> crate::cli_response::CliResponse {
    let presented = presented_bearer(query, bearer);
    if !presented.is_empty()
        && crate::session_token::validate_hook(presented).is_some()
        && crate::mail_routes::is_mail_owner_surface(path)
    {
        return crate::mail_routes::owner_only_response();
    }
    crate::cli_response::CliResponse::forbidden()
}

/// When auth fails on a dual-auth family (heartbeat, …): if the caller
/// presented a **valid scoped agent passport** on an owner-only path,
/// teach `owner_only` (exit 3) instead of the opaque
/// "Invalid or missing auth token" that made agents think their
/// passport was broken. Missing/garbage credentials still get classic
/// forbidden.
fn auth_scope_failure(
    path: &str,
    query: &str,
    bearer: Option<&str>,
) -> crate::cli_response::CliResponse {
    let presented = presented_bearer(query, bearer);
    if !presented.is_empty() && crate::session_token::validate_hook(presented).is_some() {
        // Valid passport, wrong surface — never pretend the token is invalid.
        if path.starts_with("/cli/heartbeat/") || path == "/cli/heartbeat-log" {
            return crate::cli_response::CliResponse {
                status: "403 Forbidden",
                content_type: "application/json",
                body: serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "owner_only",
                        "hint": concat!("the owner or an admin does this: the OS schedule install and the heartbeat list of every workspace are theirs. Your own workspace's heartbeats are yours: ", cli_name!(), " heartbeat schedule/list/fire/archive/remove"),
                    },
                })
                .to_string(),
            };
        }
        if path.starts_with("/cli/domains") || path == "/cli/certs/upload" {
            return crate::cli_response::CliResponse {
                status: "403 Forbidden",
                content_type: "application/json",
                body: serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "owner_only",
                        "hint": concat!("requires owner/admin — agents cannot attach or remove an apex (", cli_name!(), " domain add/remove). Hostname add/remove is ", cli_name!(), " domain name (dns_manage). Use ", cli_name!(), " domain list and ", cli_name!(), " dns on attached zones."),
                    },
                })
                .to_string(),
            };
        }
        return crate::cli_response::CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({
                "ok": false,
                "error": {
                    "code": "owner_only",
                    "hint": "requires owner/admin — ask your human",
                },
            })
            .to_string(),
        };
    }
    crate::cli_response::CliResponse::forbidden()
}

// Inline unit tests — dispatch sub-helpers
// ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_route_audit_logs_mutations_with_caller_and_never_reads() {
        let caller = "owner-token via loopback";
        for (method, path) in [
            ("POST", "/cli/tunnel/stop"),
            ("POST", "/cli/tunnel/start"),
            ("POST", "/cli/tunnel/config"),
            ("POST", "/cli/tunnel/disable"),
            ("DELETE", "/cli/tunnel/subdomains/claim"),
        ] {
            let line = tunnel_route_audit_line(method, path, caller)
                .unwrap_or_else(|| panic!("{method} {path} must be logged"));
            assert_eq!(line, format!("[tunnel/route] {method} {path} caller={caller}"));
        }
        assert_eq!(tunnel_route_audit_line("GET", "/cli/tunnel/status", caller), None);
        assert_eq!(tunnel_route_audit_line("GET", "/cli/tunnel/config", caller), None);
        assert_eq!(tunnel_route_audit_line("POST", "/cli/publish/run", caller), None);
    }

    #[test]
    fn tunnel_route_caller_names_kind_and_ingress_never_the_token() {
        let owner = "owner-secret-token-value";
        let as_owner = tunnel_route_caller(&format!("token={owner}"), owner, Ingress::Loopback);
        assert_eq!(as_owner, "owner-token via loopback");
        assert!(!as_owner.contains(owner));
        let remote = tunnel_route_caller(&format!("token={owner}"), owner, Ingress::TUNNEL_UPSTREAM);
        assert_eq!(remote, "owner-token via tunnel");
        // No credential: resolved without touching any session store.
        assert_eq!(tunnel_route_caller("", owner, Ingress::Lan), "unauthenticated via lan");
    }

    #[test]
    fn auth_scope_failure_missing_token_is_classic_forbidden() {
        let r = auth_scope_failure("/cli/heartbeat/install-launchd", "", None);
        assert_eq!(r.status, "403 Forbidden");
        assert!(
            r.body.contains("Invalid or missing auth token"),
            "missing credential must stay classic forbidden: {}",
            r.body
        );
        assert!(!r.body.contains("owner_only"));
    }

    #[test]
    fn auth_scope_failure_garbage_token_is_classic_forbidden() {
        // The garbage passport is looked up in ~/.k2/hook-sessions.json.
        let _home = crate::test_support::TempHome::new();
        let r = auth_scope_failure(
            "/cli/heartbeat/list-all",
            "token=not-a-real-passport",
            None,
        );
        assert_eq!(r.status, "403 Forbidden");
        assert!(
            r.body.contains("Invalid or missing auth token"),
            "garbage credential must stay classic forbidden: {}",
            r.body
        );
    }

    #[test]
    fn skin_dual_auth_failure_missing_token_is_classic_forbidden() {
        let r = skin_dual_auth_failure("", None);
        assert_eq!(r.status, "403 Forbidden");
        assert!(
            r.body.contains("Invalid or missing auth token"),
            "missing credential must stay classic forbidden: {}",
            r.body
        );
        assert!(!r.body.contains("owner_only"));
    }

    #[test]
    fn skin_dual_auth_failure_garbage_token_is_classic_forbidden() {
        // The garbage passport is looked up in ~/.k2/hook-sessions.json.
        let _home = crate::test_support::TempHome::new();
        let r = skin_dual_auth_failure("token=not-a-real-passport", None);
        assert_eq!(r.status, "403 Forbidden");
        assert!(
            r.body.contains("Invalid or missing auth token"),
            "garbage credential must stay classic forbidden: {}",
            r.body
        );
        assert!(!r.body.contains("owner_only"));
    }

    #[test]
    fn dispatch_unit6_post_continue_seed_is_not_a_404() {
        let resp = dispatch_unit6_post("/cli/chat/continue-seed", b"{}", &crate::sandbox_chat_routes::ReopenCaller::owner());
        assert_ne!(resp.status, "404 Not Found", "{}", resp.body);
        assert!(
            resp.body.contains("error"),
            "invalid body must fail loud: {}",
            resp.body
        );
    }

    #[test]
    fn dispatch_unit6_post_unknown_path_returns_404() {
        let resp = dispatch_unit6_post("/cli/does-not-exist", b"{}", &crate::sandbox_chat_routes::ReopenCaller::owner());
        assert_eq!(resp.status, "404 Not Found");
        assert!(
            resp.body.contains("route not found"),
            "404 body should mention 'route not found': {}",
            resp.body,
        );
    }

    #[test]
    fn dispatch_unit6_post_empty_path_returns_404() {
        // A blank path should never match a real route.
        let resp = dispatch_unit6_post("", b"{}", &crate::sandbox_chat_routes::ReopenCaller::owner());
        assert_eq!(resp.status, "404 Not Found");
    }

    #[test]
    fn dispatch_unit6_post_path_is_case_sensitive() {
        // Exact match required — upper/lower-case variants must NOT
        // route to the lowercase handler. Closing this avoids subtle
        // routing collisions if a future handler uses mixed case.
        let resp = dispatch_unit6_post("/CLI/FS/CREATE", b"{}", &crate::sandbox_chat_routes::ReopenCaller::owner());
        assert_eq!(resp.status, "404 Not Found");
    }
}

/// The settings audit's `user` when the credential has no label (never
/// expected: `token_ok` passed).
fn actor_audit_fallback(actor: crate::settings_routes::SettingsActor) -> &'static str {
    match actor {
        crate::settings_routes::SettingsActor::Owner => "owner",
        crate::settings_routes::SettingsActor::Admin => "admin",
        crate::settings_routes::SettingsActor::Member => "member",
    }
}
