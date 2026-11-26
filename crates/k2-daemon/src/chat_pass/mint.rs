//! `POST /cli/sew/pass` and `POST /cli/sew/owner-handoff` (S28 §9, S32
//! §11.1; K2 work item K7).
//!
//! ## `POST /cli/sew/pass`
//!
//! Body `{}` (Bearer credential) or exactly `{"handoff":"k2sho_…"}` (no
//! bearer). Checks, in order:
//! 1. POST only (route policy; the dispatcher 405s a GET).
//! 2. Ingress `tunnel` → 403 `loopback_only` (a pass is only useful to Sew
//!    on this box; BFFs run on the box).
//! 3. A browser-shaped head ([`has_browser_headers`]: `Origin`, any
//!    `Sec-Fetch-Site`/`-Dest`/`-User`, or a `Sec-Fetch-Mode` other than
//!    `cors`) → 403 `browser_not_allowed` (browsers always send them on a
//!    fetch POST; server BFFs don't, and Node's `fetch` sends only
//!    `Sec-Fetch-Mode: cors`).
//! 4. Body: unknown field → 400 `validation_failed`; `handoff` with a
//!    bearer → 400.
//! 5. Credential → [`super::identity`] (refusals there), or the handoff
//!    code (401 `handoff_invalid`; marked used before signing). **On an
//!    App's gateway link** (K-M4: Hearth, Meet and any other App on one
//!    box): the App's own link pass → 403 `credential_not_allowed` (it
//!    names no person); any credential but a guest session bound to THAT
//!    App → 403 `pass_wrong_link`; a handoff code → 400. The pass names
//!    the person (`k2:principal:<id>`), its `sid` is that App session and
//!    `app` in the answer is the App's service id; the audience is the
//!    box's one Sew install (`sew:<install id>`), the same for every App.
//! 5b. A Connect login (`k2:connect:<id>`): its Sew member must be
//!    delivered first (SW2: Sew never invents members). None yet → the
//!    gate writes its `connect` chat grant / queues the provision and the
//!    mint answers 503 `chat_member_pending` + `Retry-After: 2`; a blocked
//!    provision → 503 `chat_member_blocked`; its grant switched off → 403
//!    `no_chat_grant`.
//! 5c. An App session (App-governed Spaces S2): when its App holds an
//!    enabled chat key, the same gate for the person's `k2:principal:<id>`
//!    member ([`keyed_gate_refusal`]): no chat grant yet → K2 writes one
//!    (`created_by chat-key:<service id>`, within the key's
//!    `max_members`, else 403 `chat_limit`) and answers 503
//!    `chat_member_pending` + `Retry-After: 2` until Sew confirms it. A
//!    keyless App's session (Hearth, Meet) mints exactly as before.
//! 6. Rate limit per `sid` and per daemon → 429 `rate_limited` +
//!    `Retry-After`.
//! 7. Install id ([`super::link`]) → else 503 `chat_unavailable`.
//! 8. Sign with the keyring's `current` key → else 503.
//! 9. Audit (`chat-pass` / `chat-handoff`, `ok:<jti>`). Respond with
//!    `Cache-Control: no-store` (the dispatcher adds it).
//!
//! Spec v1.3 (Sew agreed 2026-10-17): the answer's `app` is the App's
//! service-id **string** (`host` for a box login); the JWS carries the
//! same string as an optional `app` claim for App sessions only
//! ([`app_claim`]); a lone `Sec-Fetch-Mode: cors` is not a browser
//! ([`has_browser_headers`]).
//!
//! The 401 for an unknown credential is not delayed and not audited per
//! request (a 128-bit-plus random token, not a password).
//!
//! **A pass is never person proof** (KM13): the response says
//! `"personProof": false` and names the provenance; the owner token's pass
//! is marked `owner-token`.
//!
//! ## `POST /cli/sew/owner-handoff`
//!
//! Body `{"confirmToken":"k2vc_…"}`. The owner token or an Owner-role
//! Connect login, plus a vault confirm for action `chat-owner-handoff`
//! (Touch ID / the Mac login sheet, the vault password, or the Connect
//! password) — never the owner token alone, so an agent can't open Sew as
//! its install owner (Rosson 2026-10-15). Loopback/LAN only; 10 mints per
//! 60 s per daemon; ≤ 5 outstanding codes. Response `{ok, code,
//! expiresInMs: 60000}`; the audit names the code by its first 8 hex of
//! SHA-256, never the code.

use serde::Deserialize;
use serde_json::{json, Value};

use k2_core::tool_hook::{ConnectChatGate, KeyedChatGate};
use k2_vault::{Actor, Role, VaultError};

use super::handoff::{self, RedeemError};
use super::identity::{self, PassIdentity, Provenance, Refusal, SewRole};
use super::link::SewStatus;
use super::ratelimit::{self, Limiter};
use super::routes::error;
use super::{ChatPassClaims, KeyError, PASS_TTL_SECS};
use crate::cli_response::CliResponse;
use crate::vault::actor::VaultCaller;
use k2_core::brand::CLI_NAME;
use k2_core::{cli_name, product_name};

pub const PASS: &str = "/cli/sew/pass";
pub const OWNER_HANDOFF: &str = "/cli/sew/owner-handoff";
pub const MAX_BODY: usize = 4 * 1024;

pub fn is_route(path: &str) -> bool {
    path == PASS || path == OWNER_HANDOFF
}

/// A response plus an optional `Retry-After` (seconds).
pub struct Reply {
    pub response: CliResponse,
    pub retry_after_secs: Option<i64>,
}

impl From<CliResponse> for Reply {
    fn from(response: CliResponse) -> Reply {
        Reply { response, retry_after_secs: None }
    }
}

/// The App gateway link a request arrived on (runtime S14). The dispatcher
/// reads it from [`crate::apps::gateway::current`] before the blocking
/// hop (the task-local doesn't cross it).
#[derive(Debug, Clone, Copy)]
pub struct OnLink<'a> {
    /// The App's label (`hearth`, `meet`), for hints.
    pub app_id: &'a str,
    /// The App's published-service id: what its guest sessions are bound to.
    pub service_id: &'a str,
    pub link_id: &'a str,
}

/// Everything the pass route reads from the request.
pub struct PassRequest<'a> {
    /// `loopback` | `lan` | `tunnel` | `app-link`.
    pub ingress: &'a str,
    pub ip: &'a str,
    /// A browser-shaped header was present ([`has_browser_headers`]).
    pub browser: bool,
    /// `Authorization: Bearer` only (never `?token=` or a cookie).
    pub bearer: Option<&'a str>,
    pub owner_token: &'a str,
    pub body: &'a [u8],
    /// Set when the request came through an App's gateway link: only a
    /// guest session of THAT App mints there (K-M4, several Apps per box).
    pub link: Option<OnLink<'a>>,
}

/// The pieces a test swaps.
pub struct Deps<'a> {
    pub now: i64,
    pub owner_connect_is_k2_owner: bool,
    pub status: &'a dyn SewStatus,
    pub sign: &'a dyn Fn(&ChatPassClaims) -> Result<String, KeyError>,
    pub limiter: &'a Limiter,
    pub codes: &'a handoff::Store,
    /// A Connect login's member gate (`(id, username)` →
    /// [`ConnectChatGate`]); live: [`k2_core::tool_hook::connect_chat_gate`].
    pub connect_gate: &'a ConnectGateFn<'a>,
    /// An App session's keyed-App gate (`(principal id, service id,
    /// username)` → [`KeyedChatGate`]); live:
    /// [`k2_core::tool_hook::keyed_chat_gate`].
    pub keyed_gate: &'a KeyedGateFn<'a>,
}

/// See [`Deps::connect_gate`].
pub type ConnectGateFn<'a> = dyn Fn(&str, &str) -> Result<ConnectChatGate, String> + 'a;
/// See [`Deps::keyed_gate`].
pub type KeyedGateFn<'a> = dyn Fn(&str, &str, &str) -> Result<KeyedChatGate, String> + 'a;

/// Seconds a BFF waits before retrying a mint whose member is queued.
pub const MEMBER_PENDING_RETRY_SECS: i64 = 2;

/// SW2: Sew never invents members, and a pass whose `sub` has no member
/// gets 403 `not_provisioned` from Sew. So a Connect login's mint first
/// makes sure its `k2:connect:<id>` member was delivered; if not, the gate
/// queues the provision and the mint answers "retry shortly" (503
/// `chat_member_pending` + `Retry-After`), never a pass Sew would refuse.
fn connect_gate_refusal(ident: &PassIdentity, d: &Deps<'_>, req: &PassRequest<'_>) -> Option<Reply> {
    if ident.provenance != Provenance::ConnectLogin {
        return None;
    }
    let id = ident.sub.strip_prefix("k2:connect:")?;
    let login = ident.actor.strip_prefix("user:").unwrap_or(&ident.actor);
    let refuse = |status: u16, code: &str, hint: &str| -> Option<Reply> {
        audit("chat-pass", &ident.actor, code, req.ingress, req.ip);
        Some(error(status, code, hint, None).into())
    };
    match (d.connect_gate)(id, login) {
        Ok(ConnectChatGate::Ready) => None,
        Ok(ConnectChatGate::Pending) => {
            audit("chat-pass", &ident.actor, "chat_member_pending", req.ingress, req.ip);
            Some(Reply {
                response: error(
                    503,
                    "chat_member_pending",
                    concat!(product_name!(), " is adding this login to chat; retry shortly"),
                    Some(json!({ "retry_after_ms": MEMBER_PENDING_RETRY_SECS * 1000 })),
                ),
                retry_after_secs: Some(MEMBER_PENDING_RETRY_SECS),
            })
        }
        Ok(ConnectChatGate::Blocked(why)) => refuse(
            503,
            "chat_member_blocked",
            &format!("this login's chat account is stuck: {why}"),
        ),
        Ok(ConnectChatGate::Disabled) => {
            refuse(403, "no_chat_grant", "this login's chat access is switched off (grant kind chat)")
        }
        Ok(ConnectChatGate::Off) => refuse(503, "chat_unavailable", "Chat and voice are not set up on this server"),
        Err(e) => {
            super::keyring::klog(format!("pass mint: connect member gate: {e}"));
            refuse(503, "chat_unavailable", concat!(product_name!(), " could not check this login's chat account"))
        }
    }
}

/// App-governed Spaces S2: a keyed App's person needs no chat grant of
/// their own, so K2 makes their `k2:principal:<id>` member itself and
/// mints only once Sew confirmed it (C6: a pass never creates a member).
/// A keyless App's session passes straight through
/// ([`KeyedChatGate::NotKeyed`]).
fn keyed_gate_refusal(ident: &PassIdentity, d: &Deps<'_>, req: &PassRequest<'_>) -> Option<Reply> {
    if ident.provenance != Provenance::AppSession {
        return None;
    }
    let app = ident.app.as_deref().filter(|a| *a != k2_core::skin::HOST_APP_ID)?;
    let pid = ident.sub.strip_prefix("k2:principal:")?;
    let username = ident.actor.strip_prefix("principal:").unwrap_or(&ident.actor);
    let refuse = |status: u16, code: &str, hint: &str, details: Option<Value>| -> Option<Reply> {
        audit("chat-pass", &ident.actor, code, req.ingress, req.ip);
        Some(error(status, code, hint, details).into())
    };
    match (d.keyed_gate)(pid, app, username) {
        Ok(KeyedChatGate::Ready | KeyedChatGate::NotKeyed) => None,
        Ok(KeyedChatGate::Pending) => {
            audit("chat-pass", &ident.actor, "chat_member_pending", req.ingress, req.ip);
            Some(Reply {
                response: error(
                    503,
                    "chat_member_pending",
                    concat!(product_name!(), " is adding this person to chat for this App; retry shortly"),
                    Some(json!({ "retry_after_ms": MEMBER_PENDING_RETRY_SECS * 1000 })),
                ),
                retry_after_secs: Some(MEMBER_PENDING_RETRY_SECS),
            })
        }
        Ok(KeyedChatGate::Blocked(why)) => refuse(503, "chat_member_blocked", &format!("this person's chat account is stuck: {why}"), None),
        Ok(KeyedChatGate::Disabled) => refuse(403, "no_chat_grant", "this person's chat access is switched off (grant kind chat)", None),
        Ok(KeyedChatGate::NoGrant) => refuse(403, "no_chat_grant", "this person has no chat access (grant kind chat)", None),
        Ok(KeyedChatGate::Limit(max)) => refuse(
            403,
            "chat_limit",
            &format!("this App's chat key already gave chat to {max} people, its ceiling (the owner raises it: {CLI_NAME} app grant <app> --kind chat-key --max N)"),
            Some(json!({ "maxMembers": max })),
        ),
        Ok(KeyedChatGate::Off) => refuse(503, "chat_unavailable", "chat isn't set up on this server", None),
        Err(e) => {
            super::keyring::klog(format!("pass mint: keyed member gate: {e}"));
            refuse(503, "chat_unavailable", concat!(product_name!(), " could not check this person's chat account"), None)
        }
    }
}

/// Whether a request head is browser-shaped: an `Origin` (every browser
/// sends it on a POST), any of `Sec-Fetch-Site` / `Sec-Fetch-Dest` /
/// `Sec-Fetch-User` (browsers send them together), or a `Sec-Fetch-Mode`
/// other than `cors`.
///
/// A lone `Sec-Fetch-Mode: cors` is NOT a browser: Node's built-in
/// `fetch` (undici) adds exactly that header to every request and nothing
/// else of the set, and K2's server SDK (`@k2/server`, which Apps use in
/// the wall) calls `fetch`. Browsers that send `Sec-Fetch-Mode` always
/// send `Sec-Fetch-Site` with it.
pub fn has_browser_headers(headers_blob: &str) -> bool {
    headers_blob.lines().skip(1).take_while(|l| !l.trim().is_empty()).any(|l| {
        let Some((n, v)) = l.split_once(':') else {
            return false;
        };
        let n = n.trim();
        let browser_only = ["origin", "sec-fetch-site", "sec-fetch-dest", "sec-fetch-user"];
        browser_only.iter().any(|b| n.eq_ignore_ascii_case(b))
            || (n.eq_ignore_ascii_case("sec-fetch-mode") && !v.trim().eq_ignore_ascii_case("cors"))
    })
}

fn audit(event: &str, user: &str, outcome: &str, ingress: &str, ip: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, user, outcome.to_string(), ingress, ip, "api"));
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PassBody {
    handoff: Option<String>,
}

fn parse_body<T: for<'de> Deserialize<'de> + Default>(body: &[u8], shape: &str) -> Result<T, CliResponse> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| {
        let msg = e.to_string();
        let hint = match msg.split('`').nth(1) {
            Some(f) if msg.starts_with("unknown field") => format!("unknown field {f}"),
            _ => format!("the body must be {shape}"),
        };
        error(400, "validation_failed", &hint, None)
    })
}

fn rate_limited(retry_ms: i64) -> Reply {
    Reply {
        response: error(
            429,
            "rate_limited",
            "too many chat passes; a BFF mints once per login and renew",
            Some(json!({ "retry_after_ms": retry_ms })),
        ),
        retry_after_secs: Some((retry_ms + 999) / 1000),
    }
}

/// The pass's `app` claim (spec v1.3): the App's service id, for an App
/// session only. The owner, a handoff, a Connect login and a box login
/// (`host`, not an App) carry none. A service id outside Sew's grammar
/// (never one K2 mints: those are lowercase UUIDs) gives `None` here, and
/// the mint refuses it ([`app_claim_refused`], decision 13).
pub fn app_claim(ident: &PassIdentity) -> Option<String> {
    if ident.provenance != Provenance::AppSession {
        return None;
    }
    let app = ident.app.as_deref().filter(|a| *a != k2_core::skin::HOST_APP_ID)?;
    if super::app_claim_ok(app) {
        Some(app.to_string())
    } else {
        super::keyring::klog(format!("pass mint: app id {app:?} is outside Sew's app grammar; no app claim"));
        None
    }
}

/// Sew decision 13 (Rosson 2026-10-28): Sew scopes a session to its App's
/// Spaces by the `app` claim, so an App session's pass ALWAYS carries it. A
/// service id outside Sew's grammar (never one K2 mints) is refused, never
/// minted without the claim (no claim = an unscoped session in Sew).
pub fn app_claim_refused(ident: &PassIdentity) -> bool {
    ident.provenance == Provenance::AppSession
        && ident.app.as_deref().is_some_and(|a| a != k2_core::skin::HOST_APP_ID && !super::app_claim_ok(a))
}

/// K-M4: on an App's link, only that App's guest sessions mint (a Meet
/// link never mints for a Hearth session, nor for the owner token or a
/// Connect login). Off a link every credential of the table applies.
pub fn link_admits(ident: &PassIdentity, link: OnLink<'_>) -> bool {
    ident.provenance == Provenance::AppSession && ident.app.as_deref() == Some(link.service_id)
}

/// agent-app-users §9: the tied person's chat-pass refusal.
pub const TIED_PENDING_RESET_MESSAGE: &str = "An agent or App set this person up, so they get no chat pass yet. It starts once they choose their own password: first sign-in with a temporary password, an invite or reset link, or the App's forgot-password flow.";

/// `POST /cli/sew/pass` with the live keyring, link and limiter.
pub fn handle_pass(req: &PassRequest<'_>) -> Reply {
    let status = super::link::SewRow;
    let sign = |c: &ChatPassClaims| super::sign_chat_pass(c);
    handle_pass_with(
        req,
        &Deps {
            now: super::keyring::now(),
            owner_connect_is_k2_owner: identity::OWNER_CONNECT_GETS_K2_OWNER,
            status: &status,
            sign: &sign,
            limiter: &ratelimit::MINTS,
            codes: &handoff::CODES,
            connect_gate: &k2_core::tool_hook::connect_chat_gate,
            keyed_gate: &k2_core::tool_hook::keyed_chat_gate,
        },
    )
}

/// [`handle_pass`] against given deps (tests).
pub fn handle_pass_with(req: &PassRequest<'_>, d: &Deps<'_>) -> Reply {
    let bearer = req.bearer.map(str::trim).filter(|b| !b.is_empty());
    if req.ingress == "tunnel" {
        audit("chat-pass", "-", "loopback_only", req.ingress, req.ip);
        return error(403, "loopback_only", "chat passes are minted on the box (loopback or LAN), never through the tunnel", None).into();
    }
    if req.browser {
        audit("chat-pass", "-", "browser_not_allowed", req.ingress, req.ip);
        return error(
            403,
            "browser_not_allowed",
            "a chat pass goes to a server-side BFF, never a browser: call this from your App's server without Origin/Sec-Fetch-Mode",
            None,
        )
        .into();
    }
    let body: PassBody = match parse_body(req.body, "{} or {\"handoff\":\"k2sho_…\"}") {
        Ok(b) => b,
        Err(r) => return r.into(),
    };

    let mut handoff_minter: Option<handoff::Redeemed> = None;
    let (ident, event) = match body.handoff {
        Some(code) => {
            if bearer.is_some() {
                return error(400, "validation_failed", "handoff and bearer are exclusive", None).into();
            }
            if req.link.is_some() {
                return error(400, "validation_failed", "an App's link never redeems an owner handoff code", None).into();
            }
            // Rate limit before the code burns, keyed on the code's sid.
            let sid = handoff::sid_for(&code);
            if let Err(ms) = d.limiter.check_and_record(&sid, d.now) {
                audit("chat-handoff", "handoff", "rate_limited", req.ingress, req.ip);
                return rate_limited(ms);
            }
            match d.codes.redeem(&code, d.now) {
                Ok(redeemed) => {
                    handoff_minter = Some(redeemed);
                    (
                        PassIdentity {
                            sub: identity::OWNER_SUB.into(),
                            sid,
                            actor: format!("handoff:{}", handoff::audit_handle(&code)),
                            provenance: Provenance::OwnerHandoff,
                            sew_role: SewRole::InstallOwner,
                            caps: Vec::new(),
                            app: None,
                        },
                        "chat-handoff",
                    )
                }
                Err(e) => {
                    let e: RedeemError = e;
                    audit("chat-handoff", "handoff", &format!("handoff_invalid:{}", e.reason()), req.ingress, req.ip);
                    return error(401, "handoff_invalid", concat!("this handoff code is unknown, used or expired; open chat again from ", product_name!()), None).into();
                }
            }
        }
        None => {
            let Some(bearer) = bearer else {
                return error(401, "unauthenticated", "send Authorization: Bearer (an App login session, a Connect login, or the owner token)", None)
                    .into();
            };
            if let Some(l) = req.link {
                // The App's own link pass names no person.
                if k2_core::skin::link::resolve_link_pass(bearer, l.link_id, l.service_id).is_some() {
                    audit("chat-pass", &format!("app:{}", l.app_id), "credential_not_allowed", req.ingress, req.ip);
                    return error(
                        403,
                        "credential_not_allowed",
                        "the App's own pass names no person: mint with the guest's session (withGuest)",
                        None,
                    )
                    .into();
                }
            }
            match identity::classify_with(bearer, req.owner_token, d.owner_connect_is_k2_owner) {
                Ok(i) => {
                    if let Some(l) = req.link {
                        if !link_admits(&i, l) {
                            audit("chat-pass", &i.actor, "pass_wrong_link", req.ingress, req.ip);
                            return error(
                                403,
                                "pass_wrong_link",
                                &format!("only a guest session of {} mints a chat pass on its link", l.app_id),
                                None,
                            )
                            .into();
                        }
                    }
                    // Before the rate limit: a "retry shortly" answer must
                    // not spend the BFF's mint budget.
                    if let Some(r) = connect_gate_refusal(&i, d, req) {
                        return r;
                    }
                    if let Some(r) = keyed_gate_refusal(&i, d, req) {
                        return r;
                    }
                    if let Err(ms) = d.limiter.check_and_record(&i.sid, d.now) {
                        audit("chat-pass", &i.actor, "rate_limited", req.ingress, req.ip);
                        return rate_limited(ms);
                    }
                    (i, "chat-pass")
                }
                Err(Refusal::Unauthenticated) => {
                    return error(401, "unauthenticated", "that credential is unknown, expired or revoked", None).into();
                }
                Err(Refusal::NotAllowed { hint, actor }) => {
                    audit("chat-pass", &actor, "credential_not_allowed", req.ingress, req.ip);
                    return error(403, "credential_not_allowed", hint, None).into();
                }
                Err(Refusal::NoChatGrant { actor }) => {
                    audit("chat-pass", &actor, "no_chat_grant", req.ingress, req.ip);
                    return error(403, "no_chat_grant", "this person has no chat access (grant kind chat)", None).into();
                }
                Err(Refusal::AgentSubject { actor }) => {
                    audit("chat-pass", &actor, "agent_subject", req.ingress, req.ip);
                    return error(
                        403,
                        "agent_subject",
                        concat!("this App login is an agent's (", cli_name!(), " app user agent): an agent is its workspace in chat, never a person, so it gets no chat pass (agents use ", cli_name!(), " chat)"),
                        None,
                    )
                    .into();
                }
                Err(Refusal::PairAgain { actor }) => {
                    audit("chat-pass", &actor, crate::connect_device_routes::PAIR_AGAIN_REASON, req.ingress, req.ip);
                    return error(
                        403,
                        crate::connect_device_routes::PAIR_AGAIN,
                        crate::connect_device_routes::PAIR_AGAIN_HINT,
                        Some(crate::connect_device_routes::pair_again_details()),
                    )
                    .into();
                }
                Err(Refusal::NoChatCaps { actor }) => {
                    audit("chat-pass", &actor, "no_chat_caps", req.ingress, req.ip);
                    return error(
                        403,
                        "no_chat_caps",
                        concat!("this person's App role holds no chat cap the App may hand out (its manifest caps, as the owner approved them): give the role chat:read or more (", cli_name!(), " app role room <role> <room> --caps …)"),
                        None,
                    )
                    .into();
                }
                Err(Refusal::TiedPendingReset { actor }) => {
                    audit("chat-pass", &actor, "tied_pending_reset", req.ingress, req.ip);
                    return error(403, "tied_pending_reset", TIED_PENDING_RESET_MESSAGE, None).into();
                }
                Err(Refusal::Unavailable(e)) => {
                    super::keyring::klog(format!("pass mint: store unavailable: {e}"));
                    audit("chat-pass", "-", "chat_unavailable", req.ingress, req.ip);
                    return error(503, "chat_unavailable", concat!(product_name!(), "'s user store is unavailable"), None).into();
                }
            }
        }
    };

    let install_id = match super::link::install_id_for_mint(d.status) {
        Ok(id) => id,
        Err(e) => {
            super::keyring::klog(format!("pass mint: no install id: {e}"));
            audit(event, &ident.actor, "chat_unavailable", req.ingress, req.ip);
            return error(503, "chat_unavailable", "Chat and voice are not set up or not reachable", None).into();
        }
    };
    // Sew 0.3.1 readiness: wait through an upgrade (≤10 s), never through a
    // stop; never start Sew from here.
    if let Err(details) = d.status.ready_gate() {
        audit(event, &ident.actor, "sew_unavailable", req.ingress, req.ip);
        let hint = details["hint"].as_str().unwrap_or("Sew is not ready").to_string();
        return error(503, "sew_unavailable", &hint, Some(details)).into();
    }
    if app_claim_refused(&ident) {
        audit(event, &ident.actor, "app_claim_invalid", req.ingress, req.ip);
        return error(
            403,
            "app_claim_invalid",
            "this App's id doesn't fit Sew's app claim, and an App session never gets a pass without one",
            None,
        )
        .into();
    }
    let app = app_claim(&ident);
    // Sew 0.5.0: an App pass always carries caps (no claim = no ceiling).
    let caps = super::app_pass_caps(ident.caps.clone(), app.as_deref());
    // Sew 0.9.0: never `voice:record` to a Sew without `voice_record_cap`.
    let caps = super::record_cap_gate(caps, d.status.voice_record_cap());
    let claims = match ChatPassClaims::new(&install_id, &ident.sub, &ident.sid, d.now)
        .and_then(|c| c.with_caps(caps))
        .and_then(|c| c.with_app(app.as_deref()))
    {
        Ok(c) => c,
        Err(e) => {
            super::keyring::klog(format!("pass mint: bad claims: {e}"));
            audit(event, &ident.actor, "chat_unavailable", req.ingress, req.ip);
            return error(503, "chat_unavailable", "the pass could not be built", None).into();
        }
    };
    let pass = match (d.sign)(&claims) {
        Ok(p) => p,
        Err(e) => {
            super::keyring::klog(format!("pass mint: signing failed: {e}"));
            audit(event, &ident.actor, "chat_unavailable", req.ingress, req.ip);
            return error(503, "chat_unavailable", "the chat-pass keys are unavailable", None).into();
        }
    };
    let outcome = match &handoff_minter {
        Some(r) => format!("redeemed:{} minted-by:{}", claims.jti, r.minted_by),
        None => format!("ok:{}", claims.jti),
    };
    audit(event, &ident.actor, &outcome, req.ingress, req.ip);
    if let Some(r) = &handoff_minter {
        // K2's own list of the owner sessions it opened (no secret: the
        // sid is a hash). It only powers the list; a failed write never
        // fails the pass, and `end --all` ends an unlisted session too.
        if let Err(e) = super::owner_sessions::record_redeemed(&claims.sid, &r.minted_by, r.minted_at, d.now) {
            k2_core::log_debug!(
                "[chat-pass] WARN owner session {} not recorded in {}: {e}",
                claims.sid,
                super::owner_sessions::path().display()
            );
        }
    }

    let expires_at = chrono::DateTime::<chrono::Utc>::from_timestamp(claims.exp, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default();
    let mut v = json!({
        "ok": true,
        "pass": pass,
        "sub": claims.sub,
        "sid": claims.sid,
        "jti": claims.jti,
        "expiresAt": expires_at,
        "expiresInMs": PASS_TTL_SECS * 1000,
        "provenance": ident.provenance.as_str(),
        "personProof": false,
        "sewRole": ident.sew_role.as_str(),
    });
    if let Some(caps) = &claims.caps {
        v["caps"] = json!(caps);
    }
    if let Some(app) = &ident.app {
        v["app"] = json!(app);
    }
    CliResponse::ok_json(v.to_string()).into()
}

// ── POST /cli/sew/owner-handoff ─────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HandoffBody {
    confirm_token: Option<String>,
}

/// Consumes a vault confirm token for `(action, actor stamp)`; returns the
/// confirm method.
pub type ConfirmTake<'a> = &'a dyn Fn(&str, &str) -> Result<String, VaultError>;

/// Owner token or an Owner-role Connect login. Install-owner is the top of
/// Sew; Admins manage the install but don't become its owner.
fn owner_gate(caller: &Result<VaultCaller, VaultError>) -> Result<Actor, CliResponse> {
    let c = match caller {
        Ok(c) => c,
        Err(e) if e.status == 401 => return Err(error(401, "unauthenticated", "send the owner token or an Owner Connect login as Authorization: Bearer", None)),
        Err(_) => return Err(error(403, "owner_only", "app passes and API keys can't open chat as its owner", None)),
    };
    if c.is_passport() {
        return Err(error(403, "owner_only", "agents never get chat's install owner; ask a person to open chat as owner", None));
    }
    match &c.actor {
        Actor::Owner | Actor::Login { role: Role::Owner, .. } => Ok(c.actor.clone()),
        _ => Err(error(403, "owner_only", "opening chat as its install owner needs the server's owner", None)),
    }
}

/// `POST /cli/sew/owner-handoff` with the live vault confirm broker.
/// Sew must be ready first (S32 Q2, Sew's design): a code for a Sew that
/// is upgrading waits ≤10 s; stopping or down refuses before the person's
/// confirm is spent.
pub fn handle_owner_handoff(ingress: &str, caller: Result<VaultCaller, VaultError>, body: &[u8]) -> Reply {
    if crate::sew::health::GATE_HANDOFF {
        if let Err(details) = crate::sew::health::mint_gate(&crate::sew::supervisor::live()) {
            let hint = details["hint"].as_str().unwrap_or("Sew is not ready").to_string();
            return error(503, "sew_unavailable", &hint, Some(details)).into();
        }
    }
    let take = |token: &str, stamp: &str| -> Result<String, VaultError> {
        let v = crate::vault::get()?;
        match v.confirm.take(token, handoff::CONFIRM_ACTION, None, stamp)? {
            k2_vault::HumanProof::Confirmed { method } => Ok(method),
            k2_vault::HumanProof::None => Err(VaultError::forbidden("vault_confirm_required", "confirm again")),
        }
    };
    handle_owner_handoff_with(ingress, caller, body, super::keyring::now(), &take, &ratelimit::HANDOFFS, &handoff::CODES)
}

pub fn handle_owner_handoff_with(
    ingress: &str,
    caller: Result<VaultCaller, VaultError>,
    body: &[u8],
    now: i64,
    take: ConfirmTake<'_>,
    limiter: &Limiter,
    codes: &handoff::Store,
) -> Reply {
    if ingress == "tunnel" {
        return error(403, "loopback_only", "open chat as owner from this server or its LAN, not through the tunnel", None).into();
    }
    let actor = match owner_gate(&caller) {
        Ok(a) => a,
        Err(r) => return r.into(),
    };
    let stamp = actor.stamp();
    let audit_user = match &actor {
        Actor::Owner => "owner-token".to_string(),
        Actor::Login { username, .. } => format!("user:{username}"),
        other => other.stamp(),
    };
    let b: HandoffBody = match parse_body(body, "{\"confirmToken\":\"k2vc_…\"}") {
        Ok(b) => b,
        Err(r) => return r.into(),
    };
    let Some(token) = b.confirm_token.as_deref().filter(|t| !t.is_empty()) else {
        audit("chat-handoff", &audit_user, "deny vault_confirm_required", ingress, "-");
        return error(
            403,
            "vault_confirm_required",
            "opening chat as its owner needs a person: confirm first (POST /cli/vault/confirm/finish with action chat-owner-handoff: Touch ID, the vault password or your Connect password), then send confirmToken",
            None,
        )
        .into();
    };
    let method = match take(token, &stamp) {
        Ok(m) => m,
        Err(e) => {
            audit("chat-handoff", &audit_user, &format!("deny {}", e.code), ingress, "-");
            return error(403, e.code, &e.hint, None).into();
        }
    };
    if let Err(ms) = limiter.check_and_record("owner-handoff", now) {
        audit("chat-handoff", &audit_user, "rate_limited", ingress, "-");
        return rate_limited(ms);
    }
    let code = match codes.mint(now, &audit_user) {
        Ok(c) => c,
        Err(e) => {
            super::keyring::klog(format!("handoff mint: {e}"));
            return error(503, "chat_unavailable", "could not make a handoff code", None).into();
        }
    };
    audit("chat-handoff", &audit_user, &format!("minted:{} via {method}", handoff::audit_handle(&code)), ingress, "-");
    let v: Value = json!({
        "ok": true,
        "code": code,
        "expiresInMs": handoff::TTL_SECS * 1000,
        "confirmedBy": method,
    });
    CliResponse::ok_json(v.to_string()).into()
}
