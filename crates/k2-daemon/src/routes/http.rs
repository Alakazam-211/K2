//! HTTP framing helpers shared by the daemon's route dispatcher.
//!
//! Extracted from `main.rs` during the 0.39.0 route refactor.
//! Everything here is plumbing — token parsing, query parsing, response
//! writing, the POST-only method gate, the OPTIONS preflight responder,
//! body reading — that the dispatcher in `routes::dispatcher` invokes on
//! every connection.
//!
//! These helpers were previously `fn` in `main.rs` (binary-private);
//! moving them under `routes/` keeps `main.rs` focused on boot +
//! migrations + watchdog.

use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use k2_core::cli_name;

/// Constant-time equality for the OWNER token compare — the crown-jewel
/// credential. A plain `==` on `&str` short-circuits on the first byte that
/// differs, so an attacker measuring response time could recover the token
/// one byte at a time. `subtle::ConstantTimeEq` compares every byte
/// regardless. Unequal lengths can't be equal (and length is not secret —
/// the owner token is a fixed-width hex string), so we short-circuit only
/// on length, then do the data compare in constant time.
///
/// Every owner-token check in the daemon (`token_is_owner`, the owner arm of
/// `token_ok`/`token_still_valid`/`actor_role`, and the `state.token`
/// compares in the dispatcher) routes through here.
pub(crate) fn ct_eq_token(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.ct_eq(b).into()
}

/// Presented bearer for dual-auth failure classification (query token or
/// Authorization header). Empty when neither is present.
pub(crate) fn presented_bearer<'a>(query: &'a str, bearer: Option<&'a str>) -> &'a str {
    bearer
        .filter(|s| !s.is_empty())
        .or_else(|| extract_token(query))
        .unwrap_or("")
}

/// Extract the raw `token=<value>` from a URL-encoded query string. No
/// full urlencoded decoding — the token is always hex so there's nothing
/// to decode. A query that names `token` more than once has no token
/// (`None`): the dispatcher refuses such a request before any gate
/// ([`repeated_security_key`]), and every other reader agrees.
pub(crate) fn extract_token(query: &str) -> Option<&str> {
    let mut found = None;
    let mut named = false;
    for pair in query.split('&') {
        if pair == "token" || pair.starts_with("token=") {
            if named {
                return None;
            }
            named = true;
            found = pair.strip_prefix("token=");
        }
    }
    found
}

/// Query keys that name a credential, a caller or what a request acts on.
/// A request may name each of these keys at most once, so every reader
/// sees the same value.
pub(crate) const SECURITY_KEYS: &[&str] = &[
    "token",
    "pass",
    "session",
    "session_id",
    "sessionId",
    "cell_session_id",
    "principal_bound",
    "id",
    "sid",
    "workspace",
    "ws",
    "agent",
    "agent_name",
    "project_id",
    "path",
    "addr",
    "from",
    "to",
    "room",
    "handle",
    "app",
    "user",
    "username",
    "grant",
    "key",
    "target",
];

/// The first security key ([`SECURITY_KEYS`]) the raw query names more
/// than once, if any. A key counts with or without a value (`id` and
/// `id=…` are both `id`).
pub(crate) fn repeated_security_key(query: &str) -> Option<&'static str> {
    let mut seen: Vec<&'static str> = Vec::new();
    for pair in query.split('&') {
        let key = pair.split_once('=').map(|(k, _)| k).unwrap_or(pair);
        if let Some(k) = SECURITY_KEYS.iter().find(|s| **s == key) {
            if seen.contains(k) {
                return Some(k);
            }
            seen.push(k);
        }
    }
    None
}

/// The dispatcher's check, before any gate: a request whose query repeats
/// a security key is answered 400 usage (its body consumed) and `true`
/// comes back (the connection then closes). Its own read buffer: the
/// dispatcher's still holds the peeked head `path_and_query` borrows.
pub(crate) async fn refuse_repeated_key(stream: &mut TcpStream, path_and_query: &str) -> bool {
    let query = path_and_query.split_once('?').map(|(_, q)| q).unwrap_or("");
    let Some(key) = repeated_security_key(query) else { return false };
    let mut buf = vec![0u8; 16 * 1024];
    let _ = read_post_body(stream, &mut buf).await;
    send_response(stream, "400 Bad Request", "application/json", &repeated_key_body(key)).await;
    true
}

/// The answer to a request that repeats a security key: 400, usage.
pub(crate) fn repeated_key_body(key: &str) -> String {
    serde_json::json!({
        "ok": false,
        "error": {
            "code": "usage",
            "hint": format!("the request names `{key}` more than once; send each of token, session, id, workspace, agent and the like once"),
        },
    })
    .to_string()
}

/// COMPAT-58: extract the `Authorization: Bearer <token>` credential from a
/// request-headers blob (the peeked request head, up through `\r\n\r\n`).
///
/// The scoped per-cell hook channel (#58) authenticates with a Bearer
/// HEADER, not `?token=`, so the credential never lands in the query string
/// — which would be captured in the daemon's recorded transcript AND any
/// access log (PRD §3.4). This is tried FIRST at the `/hook/complete` call
/// site; [`extract_token`] (`?token=`) remains the back-compat fallback, so
/// every existing query-param caller is unchanged.
///
/// The least-invasive integration choice (per the issue brief): a SIBLING
/// helper tried at the call site, rather than threading the headers blob
/// into [`extract_token`]'s `&str query` signature — which is shared by
/// `token_ok` / `token_is_owner` / `actor_role` and would ripple through
/// every owner-token caller for zero Phase-0 benefit.
///
/// Field name matched case-insensitively (RFC 9110 §5.6); the `Bearer`
/// scheme token likewise; the credential itself is case-SENSITIVE.
pub(crate) fn extract_bearer(headers_blob: &str) -> Option<&str> {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else { continue };
        let (name, rest) = line.split_at(colon);
        if !name.eq_ignore_ascii_case("authorization") {
            continue;
        }
        // Drop the ':' then split "<scheme> <credential>" on the first run
        // of whitespace.
        let value = rest[1..].trim();
        let mut parts = value.splitn(2, char::is_whitespace);
        let Some(scheme) = parts.next() else { continue };
        if !scheme.eq_ignore_ascii_case("bearer") {
            continue;
        }
        let Some(cred) = parts.next() else { continue };
        let cred = cred.trim();
        if cred.is_empty() {
            continue;
        }
        return Some(cred);
    }
    None
}

// ── Hosted web client cookie auth (PRD hosted-web-client §2.3 / §9.2) ──
//
// Browser-safe third credential source alongside `?token=` and Bearer.
// Preference order (first non-empty wins):
//   1. Authorization: Bearer <token>
//   2. ?token=<token>          (CLI / desktop — stays primary for non-browser)
//   3. Cookie: k2_session=…    (web SPA only; never the owner daemon token)
//
// Cookie value is the raw connect-users session token (same store as login).
// CSRF: when the request authenticates ONLY via cookie, mutating methods
// under /cli/* require `X-K2-Client: web` (or `X-K2-CSRF: web`). WebSocket
// upgrades are GET and are exempt. Secure (and the `__Host-` name) is set
// only when the request is https by `forwarded::Facts::secure` — omitted
// for local HTTP Caddy (http://127.0.0.1) so laptop dev can set the cookie.

// ── Cookie names (0.47.0) ───────────────────────────────────────────────
//
// Over https a session cookie is named with the `__Host-` prefix and set
// `Secure; Path=/` with no `Domain`: a browser keeps it for the exact host
// that set it. Over plain http
// (loopback dev, a LAN box without TLS) a browser refuses a `__Host-`
// cookie, so there the plain name is set, as before.
//
// Reading: the `__Host-` name first; the plain name only when the request
// has no `__Host-` one. The plain name stays accepted on https for the
// cookies set before 0.47.0, while [`legacy_names_open`] says so.
// Either name is a cookie credential: the same CSRF and Origin gates run on
// it (`cookie_only`), so an old name is accepted only behind the same rules.

/// Connect-user web session cookie over https. Value is the raw session
/// token from `connect_users::create_session`, never the owner daemon token.
pub(crate) const SESSION_COOKIE_NAME: &str = "__Host-k2_session";

/// The same session's cookie name over plain http, and its name before
/// 0.47.0 on https ([`legacy_names_open`]).
pub(crate) const PLAIN_SESSION_COOKIE_NAME: &str = "k2_session";

/// App (skin) guest session cookie over https. Distinct from
/// [`SESSION_COOKIE_NAME`] (L1). Value is a raw `k2skn_` session pass,
/// never a Connect token.
pub(crate) const SKIN_SESSION_COOKIE_NAME: &str = "__Host-k2_skin_session";

/// The App session cookie's name over plain http, and before 0.47.0.
pub(crate) const PLAIN_SKIN_SESSION_COOKIE_NAME: &str = "k2_skin_session";

/// Whether the plain (pre-0.47.0) session cookie names still count over
/// https: read when the request has no `__Host-` one, and the App session
/// cookie also set under its plain name ([`skin_session_cookie_set_lines`])
/// for Apps on an older server SDK. One window for the daemon, the App
/// door, its storage and both SDKs (`k2_core::cookie_window`): it ends by
/// itself, the later of 0.47.2 and its date. Plain http keeps the plain
/// name for good.
pub(crate) fn legacy_names_open() -> bool {
    k2_core::cookie_window::open()
}

/// The cookie name a session cookie is set under for a request that is
/// (`secure`) or isn't https.
pub(crate) const fn session_cookie_name(secure: bool) -> &'static str {
    if secure { SESSION_COOKIE_NAME } else { PLAIN_SESSION_COOKIE_NAME }
}

/// [`session_cookie_name`] for the App (skin) session cookie.
pub(crate) const fn skin_session_cookie_name(secure: bool) -> &'static str {
    if secure { SKIN_SESSION_COOKIE_NAME } else { PLAIN_SKIN_SESSION_COOKIE_NAME }
}

/// A session cookie's value, read by the rule above: the `__Host-` name
/// first, then the plain name unless the request is https and the legacy
/// window is closed (`legacy_on_https`). Head only: a body line never
/// passes for a `Cookie:` header.
pub(crate) fn read_session_cookie<'a>(
    headers_blob: &'a str,
    host_name: &str,
    plain_name: &str,
    secure: bool,
    legacy_on_https: bool,
) -> Option<&'a str> {
    let head = request_head(headers_blob);
    extract_cookie(head, host_name).or_else(|| {
        (!secure || legacy_on_https).then(|| extract_cookie(head, plain_name)).flatten()
    })
}

/// Custom header the web SPA sends on every request (and the CSRF signal
/// on cookie-only mutating POSTs). Value must be the literal `web`.
pub(crate) const CLIENT_WEB_HEADER: &str = "x-k2-client";

/// Alternate CSRF header name (same value contract as [`CLIENT_WEB_HEADER`]).
pub(crate) const CSRF_WEB_HEADER: &str = "x-k2-csrf";

/// Required value for the web-client / CSRF headers.
pub(crate) const WEB_CLIENT_VALUE: &str = "web";

// ── Hosted web client Layer 0 wall (PRD §6.7 / §9.4) ───────────────────
// When `web_client_enabled` is OFF, reject data-plane requests that look
// like the browser SPA. Distinct teaching code from remote sessions.
// CLI/desktop query-token callers without web signals pass through.

/// Wire / teaching code when the owner has shut the browser door.
pub(crate) const CODE_WEB_CLIENT_DISABLED: &str = "WEB_CLIENT_DISABLED";

/// Host suffix for the edge-terminated web path (`<sub>.app.k2.dev`).
/// Desktop E2E stays on `<sub>.k2.dev` (no `.app.` segment).
const WEB_APP_HOST_MARKER: &str = k2_core::hosts::WEB_APP_HOST_SUFFIX;

/// Teaching hint when the web-client wall is OFF.
pub(crate) const HINT_WEB_CLIENT_DISABLED: &str =
    concat!("Hosted web access is OFF on this device. Ask the owner to enable Settings → webClientEnabled (or: ", cli_name!(), " settings update '{\"webClientEnabled\":true}').");

/// First `Host:` header value (trim; may include port).
pub(crate) fn extract_host(headers_blob: &str) -> Option<&str> {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else { continue };
        let (name, rest) = line.split_at(colon);
        if name.eq_ignore_ascii_case("host") {
            let value = rest[1..].trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// The trimmed value of the first header named `name` (case-insensitive),
/// or `None` when absent/empty. Generic sibling of [`extract_host`].
pub(crate) fn extract_header<'a>(headers_blob: &'a str, name: &str) -> Option<&'a str> {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else { continue };
        let (hname, rest) = line.split_at(colon);
        if hname.eq_ignore_ascii_case(name) {
            let value = rest[1..].trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// PRD connect-login-edge-only G1: the bare `404 Not Found` a tunnel
/// scanner gets for `GET /` and `GET /account` — `text/plain`, body
/// `Not Found`, `Connection: close`. No CORS, no HTML, nothing to learn.
pub(crate) async fn send_plain_404_close(stream: &mut TcpStream) {
    let body = "Not Found";
    let resp = format!(
        "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\
         {frame}Connection: close\r\n\r\n{body}",
        body.len(),
        frame = k2_core::frame_policy::CONNECT_HEADER_LINES,
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

/// PRD connect-login-edge-only §4.1 G1: `302 Found` to the hosted web
/// client, no body, not cacheable, then close. `location` MUST be built
/// from daemon config (see `sign_in_root::tunnel_root_redirect_location`),
/// never from request data.
pub(crate) async fn send_redirect_close(stream: &mut TcpStream, location: &str) {
    let resp = format!(
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\
         Cache-Control: no-store\r\n{frame}Connection: close\r\n\r\n",
        frame = k2_core::frame_policy::CONNECT_HEADER_LINES,
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

/// True when `Cookie:` carries a Connect session cookie under either name
/// (a web-client marker: it only ever makes a request count as the web
/// client, so the legacy window doesn't apply).
fn has_session_cookie(headers_blob: &str) -> bool {
    let head = request_head(headers_blob);
    extract_cookie(head, SESSION_COOKIE_NAME).is_some() || extract_cookie(head, PLAIN_SESSION_COOKIE_NAME).is_some()
}

/// Hostname without a trailing `:port` (IPv4 / DNS). Skin Host matching
/// does not need IPv6 — `skin.*` is always a DNS label.
pub(crate) fn host_no_port(host: &str) -> &str {
    if let Some(stripped) = host.strip_prefix('[') {
        return stripped.split(']').next().unwrap_or(host);
    }
    host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
}

/// True when Host is (or is under) the hosted web path — contains
/// `.app.k2.dev` (case-insensitive; port stripped for match).
pub(crate) fn host_is_web_app(headers_blob: &str) -> bool {
    let Some(host) = extract_host(headers_blob) else {
        return false;
    };
    host_no_port(host)
        .to_ascii_lowercase()
        .contains(WEB_APP_HOST_MARKER)
}

/// prd-e2e-push-v1 rev 2 §7.1 (V15): true when a request carries the
/// Cloudflare Worker's markers (`X-K2-Client: web`, an `X-Forwarded-Host`
/// under `.app.k2.dev`) or a `.app.k2.dev` Host. A phone's push key + PSK
/// must never come that way; the daemon refuses `e2e` on such a request.
/// A belt only: the Worker sends `Host: <label>.k2.dev`, so the real
/// guarantee is the phone's (it never sends `e2e` to an `.app.k2.dev` URL).
pub(crate) fn push_key_via_web_path(headers_blob: &str) -> bool {
    // A refusal marker only: an unvouched `X-Forwarded-Host` can only get
    // this request refused (`super::forwarded`).
    has_web_client_header(headers_blob)
        || host_is_web_app(headers_blob)
        || super::forwarded::marks_web_app_host(headers_blob, WEB_APP_HOST_MARKER)
}

/// Caddy front door: reserved `skin.*` **or** a nested Connect label
/// whose target is Caddy loopback 38472. Dual filter with the Caddy
/// path-allow list: even a Connect token on this Host must not get
/// grid / PTY / Connect login / `/v1`.
pub(crate) fn host_is_skin_front_door(headers_blob: &str) -> bool {
    let Some(host) = extract_host(headers_blob) else {
        return false;
    };
    k2_core::skin_door::is_front_door_host(host_no_port(host))
}

/// Cookie class: front-door Host **or** Direct `front_door.url` host.
/// Operator `<sub>.k2.dev` (kingdom) is false.
pub(crate) fn host_is_skin_cookie_class(headers_blob: &str) -> bool {
    if host_is_skin_front_door(headers_blob) {
        return true;
    }
    let Some(host) = extract_host(headers_blob) else {
        return false;
    };
    let req = host_no_port(host).to_ascii_lowercase();
    k2_core::skin::direct_front_door_host().is_some_and(|h| h == req)
}

/// True when this request should be treated as the hosted web client for
/// the Layer-0 wall. Rule: web client header, OR session cookie, OR
/// Host contains `.app.k2.dev`.
pub(crate) fn is_web_client_request(headers_blob: &str) -> bool {
    has_web_client_header(headers_blob)
        || has_session_cookie(headers_blob)
        || host_is_web_app(headers_blob)
}

/// phone-web-off: while web access is OFF, a request
/// that presents a live Companion **device session** passes the wall even
/// though it looks like the web client (the edge stamps `X-K2-Client: web`
/// on everything it proxies, the phone's sign-in included).
///
/// The phone is recognised by the credential, never by a header: the
/// effective token (`Authorization: Bearer` or `?token=`, already folded
/// into `query` by [`effective_auth_query`]) must validate as a device
/// session, which only a redeemed pairing code mints. A cookie-borne
/// credential never passes (`cookie_only`): that is the browser session
/// the wall exists to stop. A forged `X-K2-Client` with no device session,
/// or with a password login's ordinary session, is refused as before.
pub(crate) fn device_session_passes_web_wall(query: &str, cookie_only: bool) -> bool {
    if cookie_only {
        return false;
    }
    // F6: anything not shaped like a session token never reaches the store.
    extract_token(query)
        .filter(|t| k2_core::connect_users::looks_like_session_token(t))
        .is_some_and(|t| k2_core::connect_users::validate_device_session(t).is_some())
}

/// K2 Companion (2026-11-17): while web access is OFF, `POST
/// /cli/auth/change-password` passes the wall when its `Authorization:
/// Bearer` credential is a live change-password ticket
/// (`k2_core::connect_password_ticket`) and the request isn't shaped like a
/// browser page (the edge's own markers are allowed, as for a pair). Never
/// `?token=` (0.46.18, Steward: a ticket stays out of URLs and logs) and
/// never a cookie. The caller checks the path: a ticket opens no other
/// route.
pub(crate) fn change_ticket_passes_web_wall(cookie_only: bool, headers_blob: &str) -> bool {
    !cookie_only
        && !pair_request_is_browser_shaped(headers_blob)
        && bearer_change_ticket_holder(headers_blob).is_some()
}

/// The login a live change-password ticket presented as `Authorization:
/// Bearer` may change the password of; `None` for anything else (a ticket
/// in `?token=` or a cookie is not looked at).
pub(crate) fn bearer_change_ticket_holder(headers_blob: &str) -> Option<String> {
    extract_bearer(headers_blob)
        .filter(|t| k2_core::connect_password_ticket::looks_like_ticket(t))
        .and_then(k2_core::connect_password_ticket::holder)
}

/// phone-web-off: a request whose credential is a device session that
/// ended (revoked, signed out, 30 days unused, 180 days old, replaced by a
/// re-pair, or ended with its login's sessions) is answered 403
/// `device_session_ended` on every route, so the phone knows to re-pair
/// rather than retry. Only a session-shaped token that is not the owner
/// token is looked up (F6); every other credential passes untouched.
pub(crate) fn device_session_ended_gate(query: &str, owner_token: &str) -> Option<crate::cli_response::CliResponse> {
    let tok = extract_token(query).filter(|t| k2_core::connect_users::looks_like_session_token(t))?;
    if ct_eq_token(tok, owner_token) {
        return None;
    }
    match k2_core::connect_users::token_state(tok) {
        k2_core::connect_users::TokenState::DeviceEnded => Some(crate::connect_device_routes::device_session_ended()),
        _ => None,
    }
}

/// phone-web-off F5: the redeem route refuses what only a browser page
/// sends: an `Origin` other than the Tauri webview's (or several), or a
/// `Sec-Fetch-*` header with no `Origin`. The edge's own markers
/// (`X-K2-Client: web`, `X-Forwarded-Host`) are allowed: the phone's first
/// contact may come through `<label>.app.k2.dev`.
pub(crate) fn pair_request_is_browser_shaped(headers_blob: &str) -> bool {
    let head = request_head(headers_blob);
    origin_or_fetch_metadata_is_browser(head)
}

/// [`pair_request_is_browser_shaped`] that also lets one `Origin` from
/// `allowed` through (lowercase): the webview origins an App's owner
/// listed for its phone app (`tauri://localhost`, `capacitor://localhost`,
/// app pairing CP20 / V11). The Tauri webview's are always allowed.
pub(crate) fn pair_request_is_browser_shaped_allowing(headers_blob: &str, allowed: &[String]) -> bool {
    let head = request_head(headers_blob);
    let origins: Vec<String> = head
        .lines()
        .skip(1)
        .filter_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.trim().eq_ignore_ascii_case("origin").then(|| v.trim().to_ascii_lowercase())
        })
        .collect();
    match origins.as_slice() {
        [one] if allowed.iter().any(|a| a == one) => false,
        _ => origin_or_fetch_metadata_is_browser(head),
    }
}

fn origin_or_fetch_metadata_is_browser(head: &str) -> bool {
    let origins: Vec<&str> = head
        .lines()
        .skip(1)
        .filter_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.trim().eq_ignore_ascii_case("origin").then_some(v.trim())
        })
        .collect();
    match origins.as_slice() {
        [] => head.lines().skip(1).any(|l| {
            l.split_once(':').is_some_and(|(n, _)| n.trim().to_ascii_lowercase().starts_with("sec-fetch-"))
        }),
        [one] => !TAURI_ORIGINS.contains(&one.to_ascii_lowercase().as_str()),
        _ => true,
    }
}

/// phone-web-off: true when a request is shaped like a web browser, so a
/// route that mints a phone credential must refuse it. Any of:
/// - the hosted web markers [`is_web_client_request`] checks (the edge's
///   `X-K2-Client: web`, a `k2_session` cookie, a `.app.k2.dev` Host) or an
///   `X-Forwarded-Host` under `.app.k2.dev`;
/// - an `Origin` that is not the Tauri webview's (or several `Origin`s);
/// - no `Origin` but a `Sec-Fetch-Site` / `Sec-Fetch-Mode` header.
///
/// A page cannot remove the web markers the edge adds, cannot set or drop
/// `Origin` or `Sec-*` (forbidden header names), and every browser sends
/// `Origin` on a POST. So the web app, web on or off, can never mint. A
/// non-browser client with a valid login (curl, the CLI, the desktop app,
/// the Companion) is not what web access off is about, and passes, exactly
/// as its `?token=` calls already pass the wall.
pub(crate) fn request_is_browser_shaped(headers_blob: &str) -> bool {
    let head = request_head(headers_blob);
    if is_web_client_request(head) || push_key_via_web_path(head) {
        return true;
    }
    origin_or_fetch_metadata_is_browser(head)
}

/// Layer-0 wall response when web access is OFF.
pub(crate) fn web_client_disabled_response() -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": CODE_WEB_CLIENT_DISABLED,
                "hint": HINT_WEB_CLIENT_DISABLED,
            },
        })
        .to_string(),
    }
}

/// 0.47.1: the plain words a phone shows when the wall refuses its password
/// sign-in (`error.message` on [`web_signin_disabled_response`]).
pub(crate) const MESSAGE_WEB_SIGNIN_OFF: &str = "Web sign-in is off on this server.";

/// 0.47.1: where the pairing code is, for the same refusal
/// (`error.pairHint`).
pub(crate) const PAIR_HINT_WEB_SIGNIN_OFF: &str = concat!(
    "Pair this phone instead: on the computer, open Settings → Companion → Pair a phone (or run `",
    cli_name!(),
    " users pair-phone`), then scan or type the code in the app."
);

/// The wall's answer to a password sign-in (`POST /cli/auth/login`) when web
/// access is off: [`web_client_disabled_response`] with two plain fields
/// added inside `error` (0.47.1), so a phone can say why and where the
/// pairing code is. Same status, code and hint as before.
pub(crate) fn web_signin_disabled_response() -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": CODE_WEB_CLIENT_DISABLED,
                "hint": HINT_WEB_CLIENT_DISABLED,
                "message": MESSAGE_WEB_SIGNIN_OFF,
                "pairHint": PAIR_HINT_WEB_SIGNIN_OFF,
            },
        })
        .to_string(),
    }
}


/// Extract a single cookie value from a `Cookie:` header blob.
/// Matches `name=value` case-sensitively on the name (cookie names are
/// case-sensitive per RFC 6265). Returns the first match across all
/// Cookie header lines. Value is trimmed; empty values are ignored.
pub(crate) fn extract_cookie<'a>(headers_blob: &'a str, name: &str) -> Option<&'a str> {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else { continue };
        let (hdr_name, rest) = line.split_at(colon);
        if !hdr_name.eq_ignore_ascii_case("cookie") {
            continue;
        }
        let value = rest[1..].trim();
        for part in value.split(';') {
            let part = part.trim();
            let Some((k, v)) = part.split_once('=') else { continue };
            if k.trim() == name {
                let v = v.trim();
                if !v.is_empty() {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// `Cookie: __Host-k2_session=<session_token>` (or the plain name; see
/// [`read_session_cookie`]): the web SPA auth transport.
pub(crate) fn extract_session_cookie(headers_blob: &str, secure: bool) -> Option<&str> {
    read_session_cookie(headers_blob, SESSION_COOKIE_NAME, PLAIN_SESSION_COOKIE_NAME, secure, legacy_names_open())
}

/// `Cookie: __Host-k2_skin_session=<k2skn_…>` (or the plain name): Skin
/// Host only (folded in [`effective_auth_query`], never via [`extract_token`]).
pub(crate) fn extract_skin_session_cookie(headers_blob: &str, secure: bool) -> Option<&str> {
    read_session_cookie(headers_blob, SKIN_SESSION_COOKIE_NAME, PLAIN_SKIN_SESSION_COOKIE_NAME, secure, legacy_names_open())
}

/// Every session cookie value the request carries, under any of the four
/// names, for a check that must see each credential presented (never for
/// signing in: that is [`effective_auth_query`]).
pub(crate) fn all_session_cookie_values(headers_blob: &str) -> Vec<&str> {
    let head = request_head(headers_blob);
    [SESSION_COOKIE_NAME, PLAIN_SESSION_COOKIE_NAME, SKIN_SESSION_COOKIE_NAME, PLAIN_SKIN_SESSION_COOKIE_NAME]
        .iter()
        .filter_map(|n| extract_cookie(head, n))
        .collect()
}

/// True when `X-K2-Client: web` or `X-K2-CSRF: web` is present (case-
/// insensitive header name; value compared case-insensitively after trim).
pub(crate) fn has_web_client_header(headers_blob: &str) -> bool {
    header_value_eq(headers_blob, CLIENT_WEB_HEADER, WEB_CLIENT_VALUE)
        || header_value_eq(headers_blob, CSRF_WEB_HEADER, WEB_CLIENT_VALUE)
}

/// Case-insensitive header-name match; value compared case-insensitively.
fn header_value_eq(headers_blob: &str, want_name: &str, want_value: &str) -> bool {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else { continue };
        let (name, rest) = line.split_at(colon);
        if !name.eq_ignore_ascii_case(want_name) {
            continue;
        }
        let value = rest[1..].trim();
        if value.eq_ignore_ascii_case(want_value) {
            return true;
        }
    }
    false
}

// Whether a request is https is `super::forwarded::Facts::secure`: the
// connection's own TLS, the tunnel (the edge serves https only), a Host
// under a box zone, or an https claim from a hop the daemon vouches for
// (an unsigned claim decides nothing, 0.47.0). Local `http://127.0.0.1`
// dev gets no `Secure` cookie.

/// Build the `Set-Cookie` header **value** (no `Set-Cookie:` prefix) for a
/// successful web login. `token` is the connect-user session token.
/// `secure` should be `forwarded::Facts::secure`: over https the cookie is
/// `__Host-k2_session` with `Secure` (host-only: no `Domain`, `Path=/`);
/// over plain http (loopback dev) it is `k2_session` without `Secure`.
/// Max-Age aligns with the connect-users session TTL so the cookie and
/// server record expire together.
pub(crate) fn session_cookie_set_value(token: &str, secure: bool, max_age_secs: i64) -> String {
    // Token is hex from create_session — no special cookie-octet chars.
    cookie_set_value(session_cookie_name(secure), token, "Strict", secure, max_age_secs)
}

/// The `Set-Cookie:` header lines (each with its CRLF) a logout answers
/// with: the cookie for this request's scheme, and over https also the
/// plain-named cookie a 0.46.x login set, so neither outlives the session.
pub(crate) fn session_cookie_clear_lines(secure: bool) -> String {
    clear_lines(SESSION_COOKIE_NAME, PLAIN_SESSION_COOKIE_NAME, "Strict", secure)
}

/// App (skin) session cookie. **SameSite=Lax** (not Connect Strict) so
/// email/CNAME still sends it. `__Host-k2_skin_session` + `Secure` over
/// https, `k2_skin_session` over plain http.
pub(crate) fn skin_session_cookie_set_value(token: &str, secure: bool, max_age_secs: i64) -> String {
    cookie_set_value(skin_session_cookie_name(secure), token, "Lax", secure, max_age_secs)
}

/// The `Set-Cookie:` lines (each with its CRLF) a sign-in to an App sends:
/// [`skin_session_cookie_set_value`], and over https while `legacy_open`
/// (the window, [`legacy_names_open`]) the same session under its plain
/// name too, for an App whose server SDK reads only that name (Kessel
/// Steward ruling 1). The plain one is host-only too: `Path=/`, no
/// `Domain`, HttpOnly, `Secure`, SameSite=Lax. Readers take the `__Host-`
/// one whenever it is there.
pub(crate) fn skin_session_cookie_set_lines(token: &str, secure: bool, max_age_secs: i64, legacy_open: bool) -> String {
    let mut out = format!("Set-Cookie: {}\r\n", skin_session_cookie_set_value(token, secure, max_age_secs));
    if secure && legacy_open {
        out.push_str(&format!(
            "Set-Cookie: {}\r\n",
            cookie_set_value(PLAIN_SKIN_SESSION_COOKIE_NAME, token, "Lax", true, max_age_secs)
        ));
    }
    out
}

/// [`session_cookie_clear_lines`] for the App (skin) session cookie.
pub(crate) fn skin_session_cookie_clear_lines(secure: bool) -> String {
    clear_lines(SKIN_SESSION_COOKIE_NAME, PLAIN_SKIN_SESSION_COOKIE_NAME, "Lax", secure)
}

/// One session cookie: HttpOnly, the given SameSite, `Path=/`, never a
/// `Domain`; `Secure` when `secure` (which a `__Host-` name requires).
fn cookie_set_value(name: &str, value: &str, same_site: &str, secure: bool, max_age_secs: i64) -> String {
    let mut v = format!("{name}={value}; HttpOnly; SameSite={same_site}; Path=/; Max-Age={max_age_secs}");
    if secure {
        v.push_str("; Secure");
    }
    v
}

fn clear_lines(host_name: &str, plain_name: &str, same_site: &str, secure: bool) -> String {
    let mut out = String::new();
    if secure {
        out.push_str(&format!("Set-Cookie: {}\r\n", cookie_set_value(host_name, "", same_site, true, 0)));
    }
    out.push_str(&format!("Set-Cookie: {}\r\n", cookie_set_value(plain_name, "", same_site, secure, 0)));
    out
}

/// Resolve the effective request credential and whether it is cookie-only.
///
/// Preference: Bearer → `?token=` → `k2_session` cookie. Returns
/// `(effective_query, cookie_only)` where `effective_query` always carries
/// `token=<winner>` when any source presented a non-empty credential so
/// existing [`token_ok`] / [`extract_token`] call sites keep working
/// without a signature change. `cookie_only` is true only when the
/// winner came from the cookie and neither Bearer nor query token was
/// present — the CSRF gate key.
pub(crate) fn effective_auth_query(query: &str, headers_blob: &str, secure: bool) -> (String, bool) {
    let bearer = extract_bearer(headers_blob).filter(|s| !s.is_empty());
    let qtok = extract_token(query).filter(|s| !s.is_empty());
    // L7: Skin Host folds the App session cookie and ignores the Connect
    // one; an operator Host folds the Connect cookie and ignores the App
    // one. Either by its `__Host-` name first (`read_session_cookie`).
    let cookie = if host_is_skin_cookie_class(headers_blob) {
        extract_skin_session_cookie(headers_blob, secure).filter(|s| !s.is_empty())
    } else {
        extract_session_cookie(headers_blob, secure).filter(|s| !s.is_empty())
    };

    let cookie_only = cookie.is_some() && bearer.is_none() && qtok.is_none();

    let Some(winner) = bearer.or(qtok).or(cookie) else {
        return (query.to_string(), false);
    };

    // Already the query token and nothing higher-priority → leave query alone.
    if bearer.is_none() && qtok == Some(winner) {
        return (query.to_string(), false);
    }

    // Inject / replace so token_ok + extract_token see the winner.
    let rest = strip_token_params(query);
    let effective = if rest.is_empty() {
        format!("token={winner}")
    } else {
        format!("token={winner}&{rest}")
    };
    (effective, cookie_only)
}

/// Drop every `token=` pair from a query string, preserving other params
/// (and their order). Used when re-injecting a higher-priority credential.
fn strip_token_params(query: &str) -> String {
    let mut out = String::new();
    for pair in query.split('&') {
        if pair.is_empty() || pair.starts_with("token=") {
            continue;
        }
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(pair);
    }
    out
}

/// True for every method that may change state: anything except
/// GET / HEAD / OPTIONS (0.44.4 — was a fixed POST/PUT/PATCH/DELETE list).
pub(crate) fn method_may_mutate(method: &str) -> bool {
    !matches!(method, "GET" | "HEAD" | "OPTIONS")
}

/// CSRF gate for cookie-only credentials on every state-changing method.
///
/// Returns `Some(403 response)` when the request must be rejected, else
/// `None` (proceed). Exempt: GET/HEAD/OPTIONS, the public password-authed
/// login/reset routes and skin logout, and any request that also presents
/// Bearer or `?token=` (CLI/desktop/agent path).
///
/// 0.44.4: applies on EVERY path (was `/cli/*` only) and to every method
/// other than GET/HEAD/OPTIONS. The header alone is not enough behind the
/// hosted edge Worker (it stamps `X-K2-Client: web` on every proxied
/// request), so [`cookie_origin_gate`] runs next to it.
pub(crate) fn cookie_csrf_gate(
    method: &str,
    path: &str,
    cookie_only: bool,
    headers_blob: &str,
) -> Option<crate::cli_response::CliResponse> {
    if !cookie_only {
        return None;
    }
    if !method_may_mutate(method) {
        return None;
    }
    // Public login is password-authed, not session-authed. Skin SPA POSTs
    // `/cli/skin/login` and `/cli/skin/logout` without `X-K2-Client: web`.
    // Public consume is the same class; change stays CSRF-gated.
    if path == "/cli/auth/login"
        || path == "/cli/skin/login"
        || path == "/cli/skin/logout"
        || path == "/cli/skin/password/reset"
    {
        return None;
    }
    // Head only: a text/plain body line `X-K2-Client: web` must not count.
    if has_web_client_header(request_head(headers_blob)) {
        return None;
    }
    Some(crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: r#"{"error":"csrf_required","message":"cookie auth requires X-K2-Client: web (or X-K2-CSRF: web) on mutating requests"}"#.to_string(),
    })
}

// ── Cookie Origin gate (0.44.4) ────────────────────────────────────────
//
// A cookie-only request is judged by where it comes from: its `Origin`
// (or, with none, `Sec-Fetch-Site`), which the browser sets. SameSite and
// the `X-K2-Client` header play no part in this decision.
//
// The gate runs on EVERY cookie-only request — every method, GET and
// WebSocket upgrades included — once, at the dispatcher chokepoint, before
// any route or handler runs.
//
// Allowed origins for a cookie-only request (exact scheme + host + port):
//
// 1. Same origin: `http(s)://<Host>` — the host the daemon is served on
//    (the SPA behind local Caddy, the app front door `skin.*` / nested
//    label / Direct `front_door.url`, custom domains, loopback, LAN
//    air-gap). Default ports fold (`https://x` == Host `x:443`). Host is
//    set by the browser to the target, so a foreign page cannot make it
//    match. `X-Forwarded-Host` (first value) counts the same way, but only
//    when a proxy this daemon trusts set it (0.46.20): a local reverse
//    proxy, a listed LAN proxy, or on the tunnel a request whose edge
//    signature verified (`super::forwarded`). Unsigned on the tunnel, it
//    is ignored and the request is judged by its own Host.
// 2. Hosted web client: `https://<label>.app.k2.dev` when Host is
//    `<label>.k2.dev` (one DNS label) AND `<label>` is this box's own
//    tunnel label (0.47.0, E5): the edge proxies `<label>.app.<zone>` →
//    `<label>.<zone>` and forwards Origin as-is, so the page was served on
//    exactly that edge host. Another label's edge host never counts, the
//    same rule the sign-in attestation's `sub` check (A4) keeps.
// 3. The desktop app's Tauri webview: `tauri://localhost` (macOS/Linux),
//    `http://tauri.localhost` / `https://tauri.localhost` (Windows). The
//    desktop authenticates with `?token=`, so it never reaches this gate
//    today; listed so a future cookie path keeps working.
//
// Decisions: `Origin: null`, several `Origin` headers, and any Origin with
// a path/query are refused. A state-changing method (anything but GET,
// HEAD, OPTIONS) with no `Origin` is refused too (0.47.0, E5): every
// browser sends `Origin` on such a request, so a cookie write without one
// is never the web client's. For a read (GET/HEAD, and so a WebSocket
// handshake, which browsers always give an Origin): no Origin +
// `Sec-Fetch-Site` present → only `same-origin` / `none` pass (a
// same-origin GET `fetch` sends no Origin but does send `Sec-Fetch-Site:
// same-origin`); neither header → allowed: not a browser, so it cannot be
// riding a victim's cookie (curl / server-side backends). Bearer / `?token=` callers (CLI, agents, app
// passes, API keys, Companion) never reach this gate — `cookie_only` is
// false for them. `X-K2-Client: web` is only a client hint now: the edge
// Worker injects it on every forwarded request, so it proves nothing.

/// The request line + headers of a peeked request buffer, without any
/// body bytes that arrived in the same read (cut at the first blank line).
pub(crate) fn request_head(blob: &str) -> &str {
    let crlf = blob.find("\r\n\r\n");
    let lf = blob.find("\n\n");
    match (crlf, lf) {
        (Some(a), Some(b)) => &blob[..a.min(b)],
        (Some(a), None) | (None, Some(a)) => &blob[..a],
        (None, None) => blob,
    }
}

/// Tauri desktop webview origins (see the block comment above).
pub(crate) const TAURI_ORIGINS: &[&str] =
    &["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"];

/// Split `scheme://authority` into (scheme, authority) — lowercase. `None`
/// for anything with a path, query, fragment, userinfo or an empty part.
fn parse_origin(origin: &str) -> Option<(String, String)> {
    let o = origin.trim().to_ascii_lowercase();
    let (scheme, rest) = o.split_once("://")?;
    if scheme.is_empty()
        || rest.is_empty()
        || rest.contains(['/', '?', '#', '@', ' '])
    {
        return None;
    }
    Some((scheme.to_string(), rest.to_string()))
}

/// Drop the default port for the scheme (`:443` for https/wss, `:80` for
/// http/ws) so `https://x` and Host `x:443` compare equal.
fn fold_default_port(scheme: &str, authority: &str) -> String {
    let default = match scheme {
        "https" | "wss" => ":443",
        "http" | "ws" => ":80",
        _ => "",
    };
    if !default.is_empty() {
        if let Some(stripped) = authority.strip_suffix(default) {
            return stripped.to_string();
        }
    }
    authority.to_string()
}

/// Whether `origin` is one of the daemon's own origins for this request
/// (same origin as Host, the hosted web client for this Host, or Tauri).
/// `facts`: the request's connection, which decides whether a proxy's
/// `X-Forwarded-Host` / `X-Forwarded-Proto` count (`super::forwarded`).
/// `own_label`: this box's tunnel label (rule 2 counts only that label's
/// edge host); `None` when the box has none (rule 2 never applies).
pub(crate) fn origin_allowed(
    origin: &str,
    headers_blob: &str,
    facts: &super::forwarded::Facts,
    own_label: Option<&str>,
) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    if TAURI_ORIGINS.contains(&o.as_str()) {
        return true;
    }
    let Some((scheme, authority)) = parse_origin(&o) else {
        return false;
    };
    if scheme != "http" && scheme != "https" {
        return false;
    }
    // A request that is https by `Facts::secure` (its own TLS, the tunnel,
    // a box-zone Host, a vouched https claim) accepts only an https Origin;
    // so does any `*.k2.dev` host (HSTS-preloaded `.dev`).
    let https_only = facts.secure(headers_blob);
    let origin_authority = fold_default_port(&scheme, &authority);
    // The daemon's own host names for this request: Host, plus the first
    // `X-Forwarded-Host` value when a proxy this daemon trusts set it (a
    // verified edge signature on the tunnel; see the block comment above).
    let mut hosts: Vec<String> = Vec::with_capacity(2);
    if let Some(h) = extract_host(headers_blob) {
        hosts.push(h.trim().to_ascii_lowercase());
    }
    if let Some(first) = facts.forwarded_host(headers_blob) {
        hosts.push(first);
    }
    for host in &hosts {
        if host.is_empty() || host.contains(['/', '?', '#', '@', ' ']) {
            continue;
        }
        let bare = host_no_port(host).to_string();
        let k2_dev_host = bare.ends_with(k2_core::hosts::ZONE_SUFFIX);
        // 1. Same origin (default ports folded with the Origin's scheme).
        if origin_authority == fold_default_port(&scheme, host)
            && (scheme == "https" || (!https_only && !k2_dev_host))
        {
            return true;
        }
        // 2. Hosted web client: Host `<label>.<zone>` ↔ `https://<label>.app.<zone>`
        //    for this box's own label, in any zone a box's name may be under
        //    ([`own_edge_authority`]).
        if scheme == "https" && own_edge_authority(&bare, own_label).is_some_and(|want| origin_authority == want) {
            return true;
        }
    }
    false
}

/// The sign-in edge's authority for a request whose bare `Host` is this
/// box's own name, `<own_label>.<zone>`, in any zone a box's name may be
/// under (`hosts::BOX_NAME_ZONES`: in our brands k2.dev and k5.dev, since a
/// K5 box taken over from K2 keeps its k2.dev name): the brand's own edge
/// (`hosts::app_host`) for its box zone, else `<label>.app.<zone>`, the
/// edge `cross_brand_clients::edge_for_host` advertises for that name.
/// `None` for another label, a nested one, or a host in no box zone.
pub(crate) fn own_edge_authority(bare_host: &str, own_label: Option<&str>) -> Option<String> {
    let own = own_label?.trim().to_ascii_lowercase();
    let host = bare_host.trim().trim_end_matches('.').to_ascii_lowercase();
    for zone in k2_core::hosts::BOX_NAME_ZONES {
        let Some(label) = host.strip_suffix(&format!(".{zone}")) else { continue };
        if label.is_empty() || label.contains('.') || label != own {
            return None;
        }
        if *zone == k2_core::hosts::PRIMARY_ZONE {
            let loc = super::dispatcher::app_web_root_location(label)?;
            return Some(loc.trim_end_matches('/').trim_start_matches("https://").to_string());
        }
        return super::dispatcher::app_web_root_location(label).map(|_| format!("{label}.app.{zone}"));
    }
    None
}

/// Origin gate for cookie-only credentials (0.44.4). Runs on EVERY
/// cookie-only request — every method, GET and WebSocket upgrades
/// included — on any path. Returns `Some(403)` to refuse, `None` to
/// proceed. See the block comment above for the allowlist and the
/// missing-header decisions (a state-changing `method` needs an Origin).
pub(crate) fn cookie_origin_gate(
    cookie_only: bool,
    method: &str,
    headers_blob: &str,
    facts: &super::forwarded::Facts,
    own_label: Option<&str>,
) -> Option<crate::cli_response::CliResponse> {
    if !cookie_only {
        return None;
    }
    // Head only: the peeked buffer may hold body bytes, and a body line
    // must never pass for a header.
    let headers_blob = request_head(headers_blob);
    let refused = || crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: r#"{"error":"origin_refused","message":"cookie-authenticated requests must come from this server's own web origin (cross-origin request refused)"}"#.to_string(),
    };
    // Several Origin headers is not a browser shape — refuse.
    let origins: Vec<&str> = headers_blob
        .lines()
        .filter_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.trim().eq_ignore_ascii_case("origin").then_some(v.trim())
        })
        .collect();
    match origins.as_slice() {
        [] if method_may_mutate(method) => return Some(refused()),
        [] => {}
        [one] => {
            return if origin_allowed(one, headers_blob, facts, own_label) { None } else { Some(refused()) };
        }
        _ => return Some(refused()),
    }
    match extract_header(headers_blob, "sec-fetch-site") {
        None => None,
        Some(s) if s.eq_ignore_ascii_case("same-origin") || s.eq_ignore_ascii_case("none") => None,
        Some(_) => Some(refused()),
    }
}

/// True iff the request's `?token=` is the OWNER token (the local daemon
/// token, `state.token`). This is the STRICT gate — owner-only routes
/// (user management + tunnel control) MUST use this, NOT [`token_ok`],
/// so an authenticated connect-user can't escalate.
///
/// K2SO #617: connect-user sessions deliberately do NOT satisfy this.
pub(crate) fn token_is_owner(query: &str, owner_token: &str) -> bool {
    extract_token(query).is_some_and(|tok| ct_eq_token(tok, owner_token))
}

/// Who may install an older (`allowDowngrade`) or the same (`reinstall`)
/// daemon version on purpose: the on-box owner token OR an Owner-ROLE
/// connect-user session (hosted owners never hold the on-box token and must
/// be able to recover). Admin and Member sessions, agents and unknown tokens
/// may not.
pub(crate) fn may_override_daemon_version(query: &str, owner_token: &str) -> bool {
    matches!(actor_role(query, owner_token), Some(k2_core::connect_users::Role::Owner))
}

/// Owner-OR-Admin gate in the SYNC boolean shape (mirrors `token_is_owner`),
/// for routes that already drained the request stream and return a
/// `CliResponse` themselves. Accepts the on-box owner token OR a live
/// connect-user session whose role can manage (Owner|Admin). A Member session
/// (or unknown/missing/empty token) returns false. This is the federation
/// equivalent of the async `require_owner_or_admin` used for host Restart.
pub(crate) fn token_is_owner_or_admin(query: &str, owner_token: &str) -> bool {
    actor_role(query, owner_token).is_some_and(k2_core::connect_users::can_manage_users)
}

/// F4 (prd-v1-api-completion §6) — OWNER-TIER gate for `/cli/api-keys/*`,
/// resolving the ACTING IDENTITY for the audit trail.
///
/// Hosted (K2 Cloud) customers never hold the on-box daemon token — they hold
/// an Owner-ROLE connect session — so key management authorizes EITHER:
///
/// - the owner token → `Some("owner-token")`, or
/// - a live connect-user session whose role passes `can_change_roles`
///   (Owner ONLY — the same bar as `/cli/users/set-role`; Admin does NOT
///   get key management) → `Some("user:<username>")`.
///
/// Everything else → `None` (reject): Admin/Member sessions, unknown/
/// empty tokens, and — critically — API keys themselves: a `k2sk_…` key is
/// not the owner token and never resolves to a connect session, so a key can
/// NEVER mint/list/revoke keys (the `/v1` boundary invariant — see the
/// `v1_principal` SECURITY note below).
///
/// The returned string is NON-secret (never the token) and feeds the
/// create/revoke log lines. A must-change-password Owner session never
/// reaches this gate: [`session_password_gate`] rejects it at the
/// dispatcher chokepoint first.
pub(crate) fn api_key_manager_identity(query: &str, owner_token: &str) -> Option<String> {
    owner_role_identity(query, owner_token)
}

/// [`owner_role_identity`] that also admits an **Admin** login (0.46.6):
/// the App users list and an App user's password
/// set, reset link and unlock. The handlers add the one rule this gate
/// can't see: an Admin never touches a box login
/// (`skin_routes::owner_or_admin_for`).
pub(crate) fn owner_or_admin_role_identity(query: &str, owner_token: &str) -> Option<String> {
    if let Some(a) = owner_role_identity(query, owner_token) {
        return Some(a);
    }
    let tok = extract_token(query).filter(|t| !t.is_empty())?;
    let username = k2_core::connect_users::validate_session(tok)?;
    let role = k2_core::connect_users::role_for_user(&username)?;
    (role >= k2_core::connect_users::Role::Admin).then(|| format!("user:{username}"))
}

/// OWNERSHIP-TIER gate + acting-identity resolver (the 8ca53aa F4 shape,
/// generalized): authorizes the owner TOKEN (`Some("owner-token")`) OR a
/// live connect-user session whose role passes `can_change_roles` — Owner
/// ONLY, the `/cli/users/set-role` bar; Admin does NOT pass — yielding
/// `Some("user:<username>")`. Everything else (Admin/Member
/// sessions, unknown/empty tokens, `k2sk_…` API keys — a key is neither
/// the owner token nor a session) → `None` (reject).
///
/// Used by `/cli/api-keys/*` (key management) and `POST /cli/tunnel/config`
/// (K2 Cloud subdomain re-pair — the hosted `k2cloud` service user holds an
/// Owner-ROLE session, never the on-box daemon token). The returned string
/// is NON-secret (never the token) and feeds the audit log lines. A
/// must-change-password Owner session never reaches this gate:
/// [`session_password_gate`] rejects it at the dispatcher chokepoint first.
pub(crate) fn owner_role_identity(query: &str, owner_token: &str) -> Option<String> {
    let tok = extract_token(query)?;
    if tok.is_empty() {
        return None;
    }
    if ct_eq_token(tok, owner_token) {
        return Some("owner-token".to_string());
    }
    let username = k2_core::connect_users::validate_session(tok)?;
    let role = k2_core::connect_users::role_for_user(&username)?;
    if k2_core::connect_users::can_change_roles(role) {
        Some(format!("user:{username}"))
    } else {
        None
    }
}

/// AH28 (prd-app-heartbeats-surface-v1-vs-live) — the ONE actor resolver.
/// Names who is calling, for audit rows; it never authorizes anything.
///
/// - the owner token → `owner-token`
/// - a live Connect login session (any role) → `user:<username>`
/// - an agent passport (`<sid>.<secret>`) → `agent:<workspace handle>`
/// - an app pass (`k2skn_`): login session → `app:<username>`, platform
///   token → `app-token:<name>`
///
/// Anything else → `None`. Never returns a secret.
pub(crate) fn actor_label(query: &str, owner_token: &str, bearer: Option<&str>) -> Option<String> {
    let tok = extract_token(query)
        .filter(|t| !t.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|t| !t.is_empty()))?;
    if k2_core::skin::is_skin_token(tok) {
        let pass = crate::apps::gateway::resolve_pass(tok)?;
        return Some(app_actor_label(&pass));
    }
    if ct_eq_token(tok, owner_token) {
        return Some("owner-token".to_string());
    }
    if let Some(username) = k2_core::connect_users::validate_session(tok) {
        return Some(format!("user:{username}"));
    }
    let hook = crate::session_token::validate_hook(tok)?;
    Some(agent_actor_label(&hook.principal))
}

/// AH18 app actor: `app:<username>` (login) or `app-token:<name>`.
pub(crate) fn app_actor_label(pass: &k2_core::skin::SkinPass) -> String {
    if pass.session {
        format!("app:{}", pass.username)
    } else {
        format!("app-token:{}", pass.username)
    }
}

/// AH18 agent actor: `agent:<workspace handle>`; the workspace name when
/// it has no handle, else the agent address.
pub(crate) fn agent_actor_label(p: &crate::session_token::HookPrincipal) -> String {
    let named = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::Project::get(&conn, &p.workspace_uuid)
            .ok()
            .map(|proj| {
                let h = proj.handle.trim().to_string();
                if h.is_empty() {
                    proj.name.trim().to_string()
                } else {
                    h
                }
            })
            .filter(|s| !s.is_empty())
    };
    format!("agent:{}", named.unwrap_or_else(|| p.agent_address.clone()))
}

/// The shared authorization gate for the bulk of `/cli/*` routes.
///
/// K2SO #617: a request is authorized when its `?token=` is EITHER the
/// OWNER token (`owner_token`, == `state.token`) OR a live connect-user
/// session token (validated in-memory by
/// [`k2_core::connect_users::validate_session`]). This is what lets a
/// remote connect-user — who logged in over the public tunnel with a
/// username+password and holds a session token — actually USE the daemon.
///
/// Owner-only routes (ALL `/cli/users/*` + tunnel start/stop) must NOT use
/// this; they use [`token_is_owner`] so a connect-user is barred from user
/// management + tunnel control. Tunnel config-POST uses the ownership-tier
/// [`owner_role_identity`] (owner token OR Owner-ROLE session — the K2
/// Cloud re-pair path); Admin/Member sessions stay barred there too.
pub(crate) fn token_ok(query: &str, owner_token: &str) -> bool {
    let Some(tok) = extract_token(query) else {
        return false;
    };
    // Empty token never authorizes (matches pre-#617 behavior: an empty
    // value must not slip through against a non-empty owner token, and an
    // empty session token is never issued).
    if tok.is_empty() {
        return false;
    }
    if ct_eq_token(tok, owner_token) {
        return true;
    }
    k2_core::connect_users::validate_session(tok).is_some()
}

/// Re-validate an ALREADY-EXTRACTED token mid-connection — the long-lived
/// WS loops (`/cli/sessions/grid`, `/cli/sessions/events`) call this on a
/// timer so a connect-user who is disabled/removed/role-changed (which
/// `revoke_user_sessions` drops from the in-memory session map) is kicked
/// off their LIVE socket, not just blocked on the next new request. The
/// owner token is never revoked, so it always re-validates. Empty never
/// authorizes (mirrors [`token_ok`]).
///
/// prd-voice-chat-only-members-v1 §7: every socket that calls this (and
/// `socket_access::LoginCheck`) is a Member-floor socket, so a login moved
/// to Voice & Chat only is no longer valid here: its next frame or tick
/// closes the socket, with no sign-out (the role change keeps its session).
/// `/cli/voice/events` asks [`login_still_admitted`] at its own floor.
pub(crate) fn token_still_valid(token: &str, owner_token: &str) -> bool {
    login_still_admitted(token, owner_token, super::route_policy::Floor::Member)
}

/// [`token_still_valid`] at a given route floor: the owner token always; a
/// live login whose role clears `floor` now. Empty never authorizes.
pub(crate) fn login_still_admitted(token: &str, owner_token: &str, floor: super::route_policy::Floor) -> bool {
    if token.is_empty() {
        return false;
    }
    if ct_eq_token(token, owner_token) {
        return true;
    }
    k2_core::connect_users::role_for_session(token).is_some_and(|role| floor.admits(role))
}

/// Resolve the effective permission [`Role`](k2_core::connect_users::Role)
/// for a request's `?token=` (K2SO #629).
///
/// - The OWNER token (`owner_token`, == `state.token`) ALWAYS maps to
///   `Role::Owner` — the host machine's owner is the top authority and that
///   authority lives in the daemon token, not any stored row.
/// - A live connect-user session token resolves to that user's stored role.
/// - Anything else (empty, unknown, expired) → `None` (unauthorized).
pub(crate) fn actor_role(
    query: &str,
    owner_token: &str,
) -> Option<k2_core::connect_users::Role> {
    let tok = extract_token(query)?;
    if tok.is_empty() {
        return None;
    }
    if ct_eq_token(tok, owner_token) {
        return Some(k2_core::connect_users::Role::Owner);
    }
    k2_core::connect_users::role_for_session(tok)
}

/// PRD connect-login-edge-only R1 — resolve WHO is calling
/// `POST /cli/users/set-password`: the owner token, or an Owner-ROLE
/// connect-user session (with its username, so the handler can refuse a
/// self-target). Admin/Member sessions and unknown tokens → `None`
/// (the dispatcher 403s). Password reset stays Owner-level.
pub(crate) fn set_password_actor(
    query: &str,
    owner_token: &str,
) -> Option<crate::connect_users_routes::SetPasswordActor> {
    let tok = extract_token(query)?;
    if tok.is_empty() {
        return None;
    }
    if ct_eq_token(tok, owner_token) {
        return Some(crate::connect_users_routes::SetPasswordActor::OwnerToken);
    }
    let username = k2_core::connect_users::validate_session(tok)?;
    let role = k2_core::connect_users::role_for_user(&username)?;
    if !k2_core::connect_users::can_change_roles(role) {
        return None;
    }
    Some(crate::connect_users_routes::SetPasswordActor::Session { username, role })
}

/// K2 Cloud S1 — the RESTRICTED-SESSION chokepoint for
/// `must_change_password` (prd-k2-cloud-hosted-servers §6).
///
/// While a connect-user's `must_change_password` flag is set, their
/// session token still AUTHENTICATES but may only reach the three
/// self-service routes needed to satisfy the rotation:
///
///   - `GET  /cli/auth/whoami`          (client renders the prompt)
///   - `POST /cli/auth/change-password` (the way out)
///   - `POST /cli/auth/logout`          (bail per-device)
///
/// Every OTHER route sees `403 {"error":"password_change_required"}`.
///
/// Called ONCE from the dispatcher — after the readiness gate, before
/// the route match — so it covers the whole `/cli/*` + WS surface
/// without touching any route arm (the single-chokepoint requirement).
///
/// Returns `Some(CliResponse)` when the request must be REJECTED, else
/// `None` (proceed to normal dispatch). It never AUTHORIZES anything:
///
/// - The OWNER token is never restricted → `None`.
/// - A missing/empty/unknown token → `None`; the per-route auth gates
///   keep rejecting those exactly as before.
/// - A valid session whose user is unflagged → `None`.
pub(crate) fn session_password_gate(
    path: &str,
    query: &str,
    owner_token: &str,
    is_post: bool,
) -> Option<crate::cli_response::CliResponse> {
    // Routes a restricted session may still reach. `/cli/auth/login` is
    // listed too: it's public (credential-authed, not session-authed), so
    // a stray `?token=` on it must not turn a login attempt into a 403.
    //
    // GET `/cli/users/policy` is allowlisted so the daemon-hosted account
    // portal (`/` / `/account`) can render the active password requirements
    // after login while `must_change_password` is still set. Without it,
    // forced-rotation users on Linux/cloud hosts (seed-users with the flag)
    // get 403 on the policy fetch. POST policy stays blocked (owner write).
    //
    // PRD boot-status-ghost §2.1 (Q7): `/boot-status`, `/ping` and
    // `/health` are allowlisted so a flagged session gets the PUBLIC
    // boot-status view (200), never a 403 — a client polling with its
    // token must still see the box is up.
    if matches!(
        path,
        "/cli/auth/whoami"
            | "/cli/auth/change-password"
            | "/cli/auth/logout"
            | "/cli/auth/login"
            | "/boot-status"
            | "/ping"
            | "/health"
    ) || (path == "/cli/users/policy" && !is_post)
    {
        return None;
    }
    let tok = extract_token(query)?;
    if tok.is_empty() || ct_eq_token(tok, owner_token) {
        // No credential / the owner token — never restricted.
        return None;
    }
    let username = k2_core::connect_users::validate_session(tok)?;
    if k2_core::connect_users::must_change_password(&username) {
        return Some(crate::cli_response::CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: r#"{"error":"password_change_required"}"#.to_string(),
        });
    }
    if !unchecked_phone_may_reach(path, is_post) && k2_core::connect_users::device_session_needs_own_pairing(tok) {
        return Some(crate::connect_device_routes::pair_again());
    }
    None
}

/// 0.46.20: what a phone paired from the owner token without this
/// computer's own check may still reach until the owner keeps it or the
/// person pairs it again: who it is, signing out, its own phones, and a new
/// code for itself (its password typed again). Everything else answers 403
/// `device_session_ended` with `error.details.reason`
/// `owner_keep_required`, whatever the login's role.
pub(crate) fn unchecked_phone_may_reach(path: &str, is_post: bool) -> bool {
    matches!(path, "/cli/auth/whoami" | "/cli/auth/logout" | "/cli/auth/device/pair-code")
        || (path == "/cli/auth/devices" && !is_post)
        || (path == "/cli/auth/device/pair-code/status" && !is_post)
}

/// OWNER-or-manager authorization guard (K2SO #629). Returns the actor's
/// resolved [`Role`](k2_core::connect_users::Role) when the request is
/// authorized to MANAGE users (owner token OR a session whose user
/// `can_manage_users` — i.e. Admin or Owner). On rejection it drains the
/// peeked request and sends `403 Forbidden`, returning `None`; the caller
/// MUST early-return.
///
/// This replaces the bare [`require_owner`] on the management routes so an
/// Admin connect-user can add/remove/enable/disable users, while a Member
/// (or an unknown token) is still barred.
pub(crate) async fn require_manage(
    stream: &mut TcpStream,
    buf: &mut [u8],
    query: &str,
    owner_token: &str,
) -> Option<k2_core::connect_users::Role> {
    match actor_role(query, owner_token) {
        Some(role) if k2_core::connect_users::can_manage_users(role) => Some(role),
        _ => {
            let _ = stream.read(buf).await;
            send_response(
                stream,
                "403 Forbidden",
                "application/json",
                manage_refusal_body(query, owner_token),
            )
            .await;
            None
        }
    }
}

/// The refusal body [`require_manage`] sends for a token that is missing,
/// empty or unknown. Byte-identical to every other auth gate: clients and
/// tests pin it.
pub(crate) const INVALID_OR_MISSING_TOKEN_BODY: &str = r#"{"error":"invalid or missing token"}"#;

/// 0.46.3: the refusal body for a caller who IS signed in (a Member login
/// or an agent passport) but may not manage. It used to get
/// [`INVALID_OR_MISSING_TOKEN_BODY`], which sent people chasing a token
/// problem they did not have.
pub(crate) const OWNER_ADMIN_ONLY_BODY: &str = r#"{"error":"owner/admin only","code":"owner_admin_only","message":"Only the owner or an admin can do this. You are signed in, but not as the owner or an admin."}"#;

/// Which 403 body [`require_manage`] answers with when the caller can't
/// manage: [`OWNER_ADMIN_ONLY_BODY`] for an authenticated caller (a live
/// login session below Admin, or a valid agent passport),
/// [`INVALID_OR_MISSING_TOKEN_BODY`] for everything else. Never consulted
/// for a caller who can manage.
pub(crate) fn manage_refusal_body(query: &str, owner_token: &str) -> &'static str {
    let Some(tok) = extract_token(query).filter(|t| !t.is_empty()) else {
        return INVALID_OR_MISSING_TOKEN_BODY;
    };
    let authenticated = actor_role(query, owner_token).is_some()
        || crate::session_token::validate_hook(tok).is_some();
    if authenticated {
        OWNER_ADMIN_ONLY_BODY
    } else {
        INVALID_OR_MISSING_TOKEN_BODY
    }
}

/// Parse an `application/x-www-form-urlencoded` POST body into a params
/// map, reusing the same URL-decoding parser the query string goes
/// through. Returns an empty map for empty, non-UTF-8, or JSON bodies
/// (JSON-bodied routes have their own typed parsers — this helper is
/// only for the form-bodied routes that moved long values out of the
/// query string in 0.39.45, see GH #35/#37/#29).
pub(crate) fn parse_form_body(body: &[u8]) -> std::collections::HashMap<String, String> {
    let Ok(s) = std::str::from_utf8(body) else {
        return std::collections::HashMap::new();
    };
    let s = s.trim();
    if s.is_empty() || s.starts_with('{') || s.starts_with('[') {
        return std::collections::HashMap::new();
    }
    k2_core::agent_hooks::parse_query_params(&format!("/x?{}", s))
}

/// Flatten a JSON object body into a params map (string/bool/number).
/// Empty strings are skipped. Nested objects/arrays/null are ignored.
/// Used by `/cli/publish/*` POST (`cli_post_json`) so the cell UDS and
/// TCP dispatcher share the same merge.
pub(crate) fn merge_json_object_params(
    params: &mut std::collections::HashMap<String, String>,
    body: &[u8],
) {
    if body.is_empty() {
        return;
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return;
    };
    let Some(obj) = v.as_object() else {
        return;
    };
    for (k, val) in obj {
        // A JSON body never sets the credential (Agent Isolation review
        // R3): the request was authorised from its query, header or cookie
        // before the body was read, and a `token` merged in afterwards
        // would be a second, unchecked credential for the handler (a bound
        // passport smuggled past the TCP gate).
        if k == "token" {
            if let serde_json::Value::String(t) = val {
                crate::agent_isolation::audit_body_passport(t, "a JSON body");
            }
            continue;
        }
        let s = match val {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Bool(b) => b.to_string(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => continue,
        };
        if !s.is_empty() {
            params.insert(k.clone(), s);
        }
    }
}

/// Consume the request and return its params: the query string, plus —
/// for a POST — a form or JSON-object body (0.44.4: routes that used to be
/// GET-shaped verbs now take POST; clients may keep the params in the query
/// string or move them into the body). The query wins on a clash, and a
/// body `token` is never honored (credentials come from the query /
/// Bearer / cookie fold only).
pub(crate) async fn read_request_params(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
) -> std::collections::HashMap<String, String> {
    let mut params = std::collections::HashMap::new();
    if is_post {
        let body = read_post_body(stream, buf).await;
        let trimmed = String::from_utf8_lossy(&body);
        if trimmed.trim_start().starts_with('{') {
            merge_json_object_params(&mut params, &body);
        } else {
            params.extend(parse_form_body(&body));
        }
        params.remove("token");
    } else {
        let _ = stream.read(buf).await;
    }
    params.extend(parse_params(path, query));
    params
}

/// Reassemble a full `path?query` URL and hand off to k2_core's
/// URL-decoding query parser. The core helper knows how to unescape
/// `%20`/`+` and multi-byte UTF-8 — we just combine the pieces.
pub(crate) fn parse_params(
    path: &str,
    query: &str,
) -> std::collections::HashMap<String, String> {
    let path_and_query = if query.is_empty() {
        path.to_string()
    } else {
        format!("{}?{}", path, query)
    };
    k2_core::agent_hooks::parse_query_params(&path_and_query)
}

/// Extract the project directory from query params. Accepts BOTH
/// `project=<path>` (the short form src-tauri's agent_hooks server
/// uses and the k2so CLI sends) and `project_path=<path>` (the long
/// form earlier daemon routes adopted). Empty values are treated the
/// same as missing.
#[allow(dead_code)] // covered by inline tests; reserved for future
                    // handlers that prefer the fallback over inline
                    // `need_project` lookups in `cli.rs`.
pub(crate) fn project_param(
    params: &std::collections::HashMap<String, String>,
) -> Option<String> {
    for key in &["project_path", "project"] {
        if let Some(v) = params.get(*key) {
            if !v.is_empty() {
                return Some(v.clone());
            }
        }
    }
    None
}

/// Write a single HTTP response with the canonical header set the
/// daemon emits on every route — permissive CORS for the Tauri
/// WebView, content-length, the supplied status and content-type.
///
/// **0.39.7:** This function no longer emits `Connection: close`.
/// HTTP/1.1's default is keep-alive; the dispatcher loops on the same
/// `TcpStream` to serve subsequent requests, so we let the connection
/// stay open and rely on the client-supplied `Connection: close`
/// header (or the dispatcher's idle-timeout) to tear it down.
///
/// Why this matters: macOS's WKWebView Networking process has a
/// soft `RLIMIT_NOFILE = 256`. Pre-0.39.7 every renderer fetch was a
/// fresh TCP socket because of the forced close; WKWebView's slow
/// fd cleanup left a steady stream of `CLOSE_WAIT` sockets that
/// progressively filled the table and locked up the UI after ~50min
/// of normal use. See issue #2 + `release-notes-0.39.7.md`.
pub(crate) async fn send_response(stream: &mut TcpStream, status: &str, ct: &str, body: &str) {
    send_response_with_cookie(stream, status, ct, body, None).await;
}

/// Refuse a WebSocket upgrade with the complete HTTP response `resp`. The
/// dispatcher only peeked the upgrade request, so it is read off the socket
/// first (bounded, so a request already consumed never stalls this): a
/// socket closed with unread bytes is reset, and on Windows that reset can
/// reach the client before it reads the refusal.
///
/// The App's audit row gets the refusal's status and code, like any other
/// answer ([`crate::apps::audit::note_response`]): without it, a refused dial on
/// a link reads as `101`.
pub(crate) async fn refuse_upgrade(stream: &mut TcpStream, resp: &str) {
    let mut buf = [0u8; 8192];
    let _ = tokio::time::timeout(std::time::Duration::from_millis(250), stream.read(&mut buf)).await;
    let (head, body) = resp.split_once("\r\n\r\n").unwrap_or((resp, ""));
    let status = head.lines().next().and_then(|l| l.split_once(' ')).map_or("", |(_, s)| s);
    crate::apps::audit::note_response(status, body);
    crate::slow_request::note_status(status);
    super::answer_probe::before_answer(stream).await;
    let _ = stream.write_all(resp.as_bytes()).await;
}

/// Like [`send_response`] but optionally emits a `Set-Cookie` header
/// (hosted web client login/logout). `set_cookie` is the header **value**
/// only (no `Set-Cookie:` prefix) — see [`session_cookie_set_value`] /
/// [`session_cookie_clear_value`].
pub(crate) async fn send_response_with_cookie(
    stream: &mut TcpStream,
    status: &str,
    ct: &str,
    body: &str,
    set_cookie: Option<&str>,
) {
    send_response_with_cookie_and_location(stream, status, ct, body, set_cookie, None).await;
}

/// Like [`send_response_with_cookie`] plus an optional `Location:` (HTML
/// form skin login 302). `location` is the header value only.
pub(crate) async fn send_response_with_cookie_and_location(
    stream: &mut TcpStream,
    status: &str,
    ct: &str,
    body: &str,
    set_cookie: Option<&str>,
    location: Option<&str>,
) {
    // Permission cards (PRD rev 3.1 §3.1): a refusal to an agent whose
    // switches are both on gains its `permission` object. A no-op (the same
    // bytes) while the global switch is off, and for everyone but a valid
    // agent passport.
    let explained = crate::skin_routes::explain_skin_room(status, body);
    let body: &str = &explained;
    // Who this terminal acts as, on an App or role refusal (0.46.18).
    let acting = crate::acting_as::stamp_tcp(status, body);
    let body: &str = &acting;
    let taught = crate::permission::walls::teach_tcp(status, body);
    let body: &str = &taught;
    // …and a refusal to an agent names the command agents type now (`k5`
    // while the owner's k5 switch is on and its links run k5).
    let named = crate::permission::walls::name_tcp(status, body);
    let body: &str = &named;
    // The Org Chart's feed field (an agent that hasn't read today's
    // bulletin); the same bytes while the Org Chart is off.
    let fed = crate::org_chart::feed::stamp_tcp(status, body);
    let body: &str = &fed;
    // 0.47.1: an ended Connect session's refusal says why (`details`).
    let ended = crate::session_end_stamp::stamp_tcp(status, body);
    let body: &str = &ended;
    // CORS headers on every response so the Tauri WebView (cross-
    // origin from tauri://localhost or http://localhost:5173 to
    // http://127.0.0.1:<port>) can read the body. Token auth
    // gates every real request so permissive origin adds no risk.
    // Note: hosted web SPA is same-origin via Caddy/edge proxy, so
    // cookie auth does not rely on CORS credentials mode.
    let cookie_line = match set_cookie {
        Some(v) if !v.is_empty() => format!("Set-Cookie: {v}\r\n"),
        _ => String::new(),
    };
    let location_line = match location {
        Some(v) if !v.is_empty() => format!("Location: {v}\r\n"),
        _ => String::new(),
    };
    let extra = format!("{cookie_line}{location_line}");
    let (status, resp) = wire_response(status, ct, body, &extra);
    // Runtime S19: on an App's gateway link, the per-call audit row gets
    // the result and bytes out (a no-op off a link).
    crate::apps::audit::note_response(&status, if status.starts_with("304") { "" } else { body });
    crate::slow_request::note_status(&status);
    super::answer_probe::before_answer(stream).await;
    let _ = stream.write_all(&resp).await;
}

/// The bytes of one answer: the canonical header set, `extra` header lines,
/// and the body as this request may receive it ([`crate::response_wire`]:
/// gzip off this machine, a 304 for an unchanged ETag route). Returns the
/// status actually sent with the bytes.
fn wire_response(status: &str, ct: &str, body: &str, extra: &str) -> (String, Vec<u8>) {
    let shaped = crate::response_wire::shape(&crate::response_wire::current(), status, ct, body);
    let length = if shaped.has_body { format!("Content-Length: {}\r\n", shaped.body.len()) } else { String::new() };
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {ct}\r\n\
         {length}\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Expose-Headers: *\r\n\
         {frame}{extra}{wire}\r\n",
        status = shaped.status,
        wire = shaped.headers,
        frame = k2_core::frame_policy::CONNECT_HEADER_LINES,
    );
    let mut bytes = Vec::with_capacity(head.len() + shaped.body.len());
    bytes.extend_from_slice(head.as_bytes());
    bytes.extend_from_slice(&shaped.body);
    (shaped.status, bytes)
}

/// Like [`send_response`] plus extra header lines. `extra` is zero or more
/// complete `Name: value\r\n` lines (AH17 `Retry-After`).
pub(crate) async fn send_response_with_headers(
    stream: &mut TcpStream,
    status: &str,
    ct: &str,
    body: &str,
    extra: &str,
) {
    // Permission cards: as in `send_response_with_cookie_and_location`.
    let explained = crate::skin_routes::explain_skin_room(status, body);
    let body: &str = &explained;
    let acting = crate::acting_as::stamp_tcp(status, body);
    let body: &str = &acting;
    let taught = crate::permission::walls::teach_tcp(status, body);
    let body: &str = &taught;
    // …and a refusal to an agent names the command agents type now (`k5`
    // while the owner's k5 switch is on and its links run k5).
    let named = crate::permission::walls::name_tcp(status, body);
    let body: &str = &named;
    // The Org Chart's feed field (an agent that hasn't read today's
    // bulletin); the same bytes while the Org Chart is off.
    let fed = crate::org_chart::feed::stamp_tcp(status, body);
    let body: &str = &fed;
    let ended = crate::session_end_stamp::stamp_tcp(status, body);
    let body: &str = &ended;
    let (status, resp) = wire_response(status, ct, body, extra);
    crate::apps::audit::note_response(&status, if status.starts_with("304") { "" } else { body });
    crate::slow_request::note_status(&status);
    super::answer_probe::before_answer(stream).await;
    let _ = stream.write_all(&resp).await;
}

/// T1 — 429 for an IP over 5 login POSTs / 300s. JSON body, `Retry-After: 300`,
/// no 500ms 401 delay. CORS matches [`send_response`] so a web client can
/// read the error.
pub(crate) async fn send_login_rate_limited(stream: &mut TcpStream) {
    let body = r#"{"error":"rate_limited"}"#;
    let resp = format!(
        "HTTP/1.1 429 Too Many Requests\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Retry-After: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Expose-Headers: *\r\n\
         {frame}\r\n{body}",
        body.len(),
        crate::login_throttle::WINDOW_SECS,
        frame = k2_core::frame_policy::CONNECT_HEADER_LINES,
    );
    super::answer_probe::before_answer(stream).await;
    let _ = stream.write_all(resp.as_bytes()).await;
}

/// Respond to a CORS preflight (OPTIONS) with permissive headers so
/// the WebView accepts the subsequent GET/POST. 204 No Content is
/// the conventional preflight response status.
///
/// **0.46.10:** says `Connection: close`, because the dispatcher closes
/// the socket after a preflight (`DispatchOutcome::Done`). Without the
/// header the client may treat the socket as reusable (HTTP/1.1
/// keep-alive), send the authorized GET/POST on it, and lose that
/// request when the socket closes under it. WebKit then reports a
/// CORS failure or "Load failed" for a request the daemon never saw,
/// which a remote desktop client read as its host going down.
pub(crate) async fn send_cors_preflight(stream: &mut TcpStream) {
    // X-K2-Client / X-K2-CSRF listed so a future cross-origin web SPA
    // preflight accepts the CSRF header (same-origin hosted path does
    // not need preflight for simple same-origin POSTs).
    let resp = "HTTP/1.1 204 No Content\r\n\
        Access-Control-Allow-Origin: *\r\n\
        Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
        Access-Control-Allow-Headers: Content-Type, Authorization, X-K2-Client, X-K2-CSRF\r\n\
        Access-Control-Max-Age: 600\r\n\
        Content-Length: 0\r\n\
        Connection: close\r\n\r\n";
    let _ = stream.write_all(resp.as_bytes()).await;
}

/// Parse a `Connection:` header value from a request-headers blob
/// (the first chunk of the request, up through `\r\n\r\n`) and
/// return `true` iff it explicitly requests `close`.
///
/// 0.39.7: the dispatcher uses this to decide whether to break out
/// of the keep-alive loop after responding. HTTP/1.1's default is
/// keep-alive, so absence of the header (or any non-`close` value)
/// means "keep the socket open." Comparison is ASCII-case-insensitive
/// per RFC 9110 §5.6.
pub(crate) fn request_wants_close(headers_blob: &str) -> bool {
    for line in headers_blob.lines() {
        // Header lines are `Field-Name: value` with optional folding
        // (which RFC 7230 deprecated; we don't handle it). Locate the
        // colon, lowercase the field name in-place via ASCII.
        let Some(colon) = line.find(':') else { continue };
        let name = &line[..colon];
        if !name.eq_ignore_ascii_case("connection") {
            continue;
        }
        let value = line[colon + 1..].trim();
        // `Connection` is comma-separated tokens (e.g.
        // `keep-alive, Upgrade`). Match `close` token-wise.
        for tok in value.split(',') {
            if tok.trim().eq_ignore_ascii_case("close") {
                return true;
            }
        }
    }
    false
}

/// Return `true` iff the request advertises a `Transfer-Encoding` whose
/// final coding is `chunked` (RFC 9112 §6.1).
///
/// H5 (E2E splice hardening): the daemon's body reader
/// ([`read_post_body`]) is **Content-Length-driven only** — it does not
/// decode chunked framing. Accepting a chunked POST would leave the
/// chunk size-lines + trailers unconsumed in the keep-alive stream, and
/// the dispatcher would mis-parse those bytes as the next request
/// (request smuggling / keep-alive desync). The dispatcher rejects any
/// request for which this returns `true` with a 400 + connection close.
///
/// Per RFC 9112 a `Transfer-Encoding` header makes the message chunked
/// when `chunked` is the final encoding; in practice clients only ever
/// send the bare `chunked` token, but we match it token-wise to be safe
/// and case-insensitively per RFC 9110 §5.6.
pub(crate) fn request_is_chunked(headers_blob: &str) -> bool {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else { continue };
        let name = &line[..colon];
        if !name.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        let value = line[colon + 1..].trim();
        // `Transfer-Encoding` is a comma-separated list; chunked, when
        // present, is the data-framing coding. Treat ANY `chunked` token
        // as "we can't frame this" — we refuse rather than try to decode.
        for tok in value.split(',') {
            if tok.trim().eq_ignore_ascii_case("chunked") {
                return true;
            }
        }
    }
    false
}

/// Method-gate guard for POST-only `/cli/*` routes.
///
/// Per the [`feedback_post_only_route_guards`] memory: every mutating
/// `/cli/*` route must reject non-POST methods at the handler top, NOT
/// rely on the top-level dispatch's GET/POST allowlist — that allowlist
/// only blocks methods like PUT/DELETE/HEAD, it does NOT block GET on
/// POST-allowlisted routes. Without an explicit per-handler gate, a
/// `curl http://127.0.0.1:<port>/cli/dangerous-route?token=X` GET would
/// silently trigger the mutation.
///
/// Returns `true` when the request is a POST and the caller should
/// continue; returns `false` after sending a `405 Method Not Allowed`
/// response, in which case the caller MUST early-return without touching
/// the stream further. The peeked request bytes are drained on rejection
/// so the response actually goes out.
///
/// Usage:
///
/// ```text
/// if !require_post(&mut stream, &mut buf, is_post).await { return; }
/// ```
pub(crate) async fn require_post(stream: &mut TcpStream, buf: &mut [u8], is_post: bool) -> bool {
    if is_post {
        return true;
    }
    let _ = stream.read(buf).await;
    send_response(
        stream,
        "405 Method Not Allowed",
        "application/json",
        r#"{"error":"POST required"}"#,
    )
    .await;
    false
}

/// OWNER-only authorization guard for the strict `/cli/*` routes (user
/// management + tunnel control). Returns `true` when the request's
/// `?token=` is the owner token and the caller should continue; returns
/// `false` after draining the peeked request and sending `403 Forbidden`,
/// in which case the caller MUST early-return.
///
/// K2SO #617: this is deliberately distinct from the [`token_ok`] gate
/// used by the rest of `/cli/*`. A connect-user's session token passes
/// `token_ok` (general daemon access) but fails this — so a connect-user
/// can USE the daemon yet cannot manage users or control the host's
/// tunnel. The 403 body matches the shared shape every other gate emits
/// so clients key off one error string.
pub(crate) async fn require_owner(
    stream: &mut TcpStream,
    buf: &mut [u8],
    query: &str,
    owner_token: &str,
) -> bool {
    if token_is_owner(query, owner_token) {
        return true;
    }
    let _ = stream.read(buf).await;
    send_response(
        stream,
        "403 Forbidden",
        "application/json",
        r#"{"error":"invalid or missing token"}"#,
    )
    .await;
    false
}

/// OWNER-or-ADMIN authorization guard (K2SO #660). Returns `true` when the
/// request is authorized to perform a privileged HOST-level operation —
/// either the owner token is presented, OR a live connect-user session whose
/// role is `Owner` or `Admin` (`can_manage_users`). A `Member` session (or an
/// unknown/missing/empty token) is rejected with `403 Forbidden`, after which
/// the caller MUST early-return.
///
/// Why this is distinct from [`require_owner`]: restarting the host over K2
/// Connect can ONLY be authorized with a connect-user SESSION token (the
/// remote user never holds the on-box owner token). [`require_owner`] would
/// 403 that legitimate request. This guard broadens authorization to the same
/// owner-or-admin tier [`require_manage`] uses for user management, but in a
/// boolean (non-role-returning) shape that mirrors [`require_owner`] so the
/// restart arm reads as a single drop-in swap. Exactly ONE response is
/// written: success returns without touching the stream, rejection drains the
/// peeked request and sends ONE `403`.
pub(crate) async fn require_owner_or_admin(
    stream: &mut TcpStream,
    buf: &mut [u8],
    query: &str,
    owner_token: &str,
) -> bool {
    match actor_role(query, owner_token) {
        Some(role) if k2_core::connect_users::can_manage_users(role) => true,
        _ => {
            let _ = stream.read(buf).await;
            send_response(
                stream,
                "403 Forbidden",
                "application/json",
                r#"{"error":"invalid or missing token"}"#,
            )
            .await;
            false
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// P3a (sandbox / K2-as-a-server) — the `/v1/*` API-key auth tier.
// ─────────────────────────────────────────────────────────────────────
//
// The EXTERNAL security boundary. `/v1/*` routes authenticate with EITHER an
// owner-minted API key (`k2sk_…`, presented as `Authorization: Bearer` —
// preferred — or `?token=`) OR the on-box owner token (own-use convenience).
// A valid credential maps to a [`V1Principal`]; the route layer gates on it.
//
// Credential precedence MIRRORS the `/hook/complete` call site: the Bearer
// HEADER is preferred (keeps the secret out of the URL/query — which lands in
// access logs + the recorded transcript), with `?token=` as the fallback so a
// simple client can still authenticate. Empty creds never authorize.
//
// SECURITY: an API key resolves ONLY to a `/v1/*` principal. It can NEVER mint,
// list, or revoke keys — that surface (`/cli/api-keys/*`) is gated on the OWNER
// token, NOT on `v1_principal`.

/// A resolved principal authorized for the external `/v1/*` surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum V1Principal {
    /// The on-box owner token (own-use). Highest authority; no associated BYO
    /// LLM cred (the owner's sessions resolve credentials by the existing
    /// per-workspace / on-device paths).
    Owner,
    /// An owner-minted API key. Carries the resolved [`ApiPrincipal`] the P3b
    /// policy-resolver consumes (id, optional BYO anthropic key, scope).
    Api(k2_core::api_keys::ApiPrincipal),
}

impl V1Principal {
    /// A stable, NON-secret identity string for logs / the `/v1/ping` echo:
    /// `"owner"` for the owner token, else the API key's `api_keys.id`.
    pub(crate) fn display_id(&self) -> String {
        match self {
            V1Principal::Owner => "owner".to_string(),
            V1Principal::Api(p) => p.id.clone(),
        }
    }

    /// Phase 0 capability gate. Owner principal always has every capability;
    /// API keys carry their stored flags. Used by host-sessions / canonical
    /// message / sandbox route families (missing cap → uniform 404).
    pub(crate) fn has_capability(&self, cap: V1Capability) -> bool {
        match self {
            V1Principal::Owner => true,
            V1Principal::Api(p) => match cap {
                V1Capability::HostSessions => p.capabilities.host_sessions,
                V1Capability::CanonicalMessage => p.capabilities.canonical_message,
                V1Capability::Sandboxes => p.capabilities.sandboxes,
                V1Capability::Db => p.capabilities.db,
            },
        }
    }
}

/// Phase 0 — the three `/v1` door families gated by API-key capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V1Capability {
    /// `/v1/w/<ws>/host-sessions*`
    HostSessions,
    /// `POST /v1/w/<ws>/message`
    CanonicalMessage,
    /// `/v1/sandboxes*` and `/v1/w/<ws>/sessions*`
    Sandboxes,
    /// `/v1/w/<ws>/db*` (create / migrate / GET dump). Fail-closed.
    Db,
}

/// Pick the credential a `/v1/*` request presents: the Bearer header (preferred)
/// when non-empty, else `?token=`. Returns `None` when neither is present/empty.
fn v1_credential<'a>(query: &'a str, bearer: Option<&'a str>) -> Option<&'a str> {
    if let Some(b) = bearer {
        let b = b.trim();
        if !b.is_empty() {
            return Some(b);
        }
    }
    extract_token(query).filter(|t| !t.is_empty())
}

/// Resolve the presented credential to an API-key principal, or `None`. Used by
/// the combined [`v1_principal`]; exposed separately so a future API-key-only
/// route can gate on exactly the key tier (never the owner token).
pub(crate) fn api_principal(
    query: &str,
    bearer: Option<&str>,
) -> Option<k2_core::api_keys::ApiPrincipal> {
    let cred = v1_credential(query, bearer)?;
    k2_core::api_keys::resolve_api_key(cred)
}

/// The `/v1/*` auth gate. Returns a [`V1Principal`] when the request presents
/// EITHER the owner token (→ [`V1Principal::Owner`], own-use convenience) OR a
/// valid non-revoked API key (→ [`V1Principal::Api`]); `None` (→ 401) otherwise.
///
/// The owner token is checked FIRST (constant-time) so the owner never pays a
/// DB lookup; a non-owner credential then falls through to the API-key
/// resolver. Empty/missing/garbage → `None`.
pub(crate) fn v1_principal(
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> Option<V1Principal> {
    let cred = v1_credential(query, bearer)?;
    // Owner token wins (own-use); constant-time compare like every owner gate.
    if ct_eq_token(cred, owner_token) {
        return Some(V1Principal::Owner);
    }
    // Otherwise it must be a valid, non-revoked API key.
    api_principal(query, bearer).map(V1Principal::Api)
}

/// Composer 1c (D4) — the capability decision for the session-scoped
/// `POST /cli/terminal/send-message` route.
///
/// This route instructs an agent running `--dangerously-skip-permissions`
/// (= full shell + fs RCE), so the gate is server-enforced and fails
/// CLOSED. Three outcomes:
///
/// - [`SendMessageAuth::Owner`] — the request carries the OWNER token. The
///   owner is ALWAYS allowed. The caller resolves the attributed `from`
///   server-side via `workspace_msg::resolve_owner_from()`.
/// - [`SendMessageAuth::ConnectUser`] — a live connect-user session whose
///   stored role is Member or above. Carries the daemon-resolved
///   `username` — the `from` attribution (D3: resolved from the token,
///   NEVER the request body).
/// - [`SendMessageAuth::Denied`] — anything else (missing/unknown/expired/
///   revoked token, or a session whose user no longer has a role). The
///   caller MUST drain-then-403 (mirror [`require_manage`]).
///
/// The per-agent "Let agents on other servers message this agent" switch
/// (`projects.allow_remote_instruct` OR the app-level `allowRemoteInstruct`
/// master) does NOT gate this route: people who log in
/// here are decided by their role, not that switch. The switch covers
/// federated agents only (`federation_routes::handle_inbound` + the roster).
///
/// A revoked connect-user fails here at request time (`validate_session`
/// returns `None` once `revoke_user_sessions` drops the in-memory entry);
/// the dispatcher re-validates again at inject time for the mid-flight
/// revocation window (M2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SendMessageAuth {
    /// Owner token — always allowed.
    Owner,
    /// Connect-user login (Member or above). Carries the daemon-resolved
    /// username used as the `from` attribution.
    ConnectUser { username: String },
    /// Reject — caller drains the body then sends 403.
    Denied,
}

/// Decide whether a `send-message` request is authorized (Composer 1c, D4).
/// See [`SendMessageAuth`]. App/skin guests (`k2skn_`) are not connect-user
/// sessions, so they never pass here; they keep their own room grants.
pub(crate) fn authorize_send_message(query: &str, owner_token: &str) -> SendMessageAuth {
    // Owner is always allowed.
    if token_is_owner(query, owner_token) {
        return SendMessageAuth::Owner;
    }
    // Resolve the username server-side from the token (D3) — never the body.
    // A revoked/expired token returns None here → Denied.
    let Some(username) = extract_token(query).and_then(k2_core::connect_users::validate_session)
    else {
        return SendMessageAuth::Denied;
    };
    // Role floor: Member or above. Every login role is >= Member today (the
    // Viewer role was removed); the check keeps the floor explicit so a
    // future sub-Member role fails closed here.
    match k2_core::connect_users::role_for_user(&username) {
        Some(role) if role >= k2_core::connect_users::Role::Member => {
            SendMessageAuth::ConnectUser { username }
        }
        _ => SendMessageAuth::Denied,
    }
}

/// Read the body of a POST request. Consumes the request line and
/// headers from the peeked stream, then returns whatever bytes
/// follow the `\r\n\r\n` separator up to the Content-Length header.
///
/// MVP implementation — assumes the full request arrived in the
/// 4KB peek buffer (fine for the single JSON AgentSignal payloads
/// E7 + E8 handle). Production-grade Content-Length-driven
/// streaming is deferred; the largest signal we expect is ~1KB, so
/// 4KB is 4× the headroom.
pub(crate) async fn read_post_body(stream: &mut TcpStream, buf: &mut [u8]) -> Vec<u8> {
    let body = read_post_body_raw(stream, buf).await;
    // Permission cards: the refusal wrapper may name a value from the body
    // (a no-op unless the request was noted, i.e. the global switch is on).
    super::pass_gate::note_body(&body);
    body
}

async fn read_post_body_raw(stream: &mut TcpStream, buf: &mut [u8]) -> Vec<u8> {
    // The files gate (`fs_scope`) already read and checked this request's
    // body: hand that over, the socket holds no more of this request.
    if let Some(body) = crate::fs_scope::take_body() {
        return body;
    }
    // Phase 4.5: the old single-read version worked with curl (which
    // batches headers + body into one TCP send) but broke with
    // browser fetch, which sends headers in one packet and body in
    // a separate packet. A single `stream.read()` would only return
    // the headers, leaving the body unread — and the JSON parser
    // got "EOF at column 0".
    //
    // Loop until we have the full body: read headers (first chunk),
    // parse Content-Length, then keep reading until we've got that
    // many body bytes or EOF.
    let mut accumulated: Vec<u8> = Vec::new();
    let mut header_end: Option<usize> = None;
    let mut content_length: Option<usize> = None;

    loop {
        // Read into `buf` and append to `accumulated` until headers
        // end is found.
        let n = match stream.read(buf).await {
            Ok(0) => break, // EOF
            Ok(n) => n,
            Err(_) => return Vec::new(),
        };
        accumulated.extend_from_slice(&buf[..n]);

        if header_end.is_none() {
            if let Some(pos) = accumulated
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let headers_str =
                    std::str::from_utf8(&accumulated[..pos]).unwrap_or("");
                content_length = headers_str.lines().find_map(|line| {
                    let lower = line.to_ascii_lowercase();
                    lower
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                });
            }
        }

        // Once headers end is known, check if we have the whole body.
        if let (Some(body_start), Some(clen)) = (header_end, content_length) {
            if accumulated.len() >= body_start + clen {
                return accumulated[body_start..body_start + clen].to_vec();
            }
        }
        // Without Content-Length, fall back to "one read gave us
        // everything" heuristic once we've seen the headers.
        if let (Some(body_start), None) = (header_end, content_length) {
            return accumulated[body_start..].to_vec();
        }
    }

    // EOF before we got the full body (or before headers ended).
    // Return whatever we have between header end and EOF; caller's
    // parser will surface a helpful error if it's incomplete.
    if let Some(body_start) = header_end {
        if accumulated.len() > body_start {
            return accumulated[body_start..].to_vec();
        }
    }
    Vec::new()
}

/// A POST body refused by [`read_post_body_capped`] before it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BodyTooLarge {
    /// The `Content-Length` the client declared, when it sent one.
    pub declared: Option<usize>,
    /// Bytes actually read off the socket (head + any body bytes that
    /// arrived with it). Never more than `max` + one read past the head.
    pub read: usize,
    /// Declared body bytes the client has yet to send (`Content-Length`
    /// minus what was already read past the head). `None` when there was
    /// no `Content-Length`. [`drain_refused_body`] reads this much.
    pub remaining: Option<usize>,
}

/// Most bytes [`drain_refused_body`] reads and throws away.
pub(crate) const REFUSED_BODY_DRAIN_MAX: usize = 8 * 1024 * 1024;
/// How long [`drain_refused_body`] waits, in total, for the rest of a
/// refused body.
pub(crate) const REFUSED_BODY_DRAIN_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(5);

/// After a refusal was written (413), read and discard the rest of the
/// body the client is still sending — `remaining` bytes (or, with no
/// `Content-Length`, until EOF), at most [`REFUSED_BODY_DRAIN_MAX`] and
/// [`REFUSED_BODY_DRAIN_TIMEOUT`] — so the socket closes cleanly. Closing
/// with unread bytes in the receive buffer makes the kernel (Linux) answer
/// with a reset, and a client still writing its body then sees
/// "connection reset" instead of the 413. Never buffers: one small
/// scratch buffer, reused. Returns the bytes drained.
pub(crate) async fn drain_refused_body<R>(stream: &mut R, remaining: Option<usize>) -> usize
where
    R: tokio::io::AsyncRead + Unpin,
{
    let want = remaining.unwrap_or(REFUSED_BODY_DRAIN_MAX).min(REFUSED_BODY_DRAIN_MAX);
    let deadline = tokio::time::Instant::now() + REFUSED_BODY_DRAIN_TIMEOUT;
    let mut scratch = [0u8; 16 * 1024];
    let mut drained = 0usize;
    while drained < want {
        let take = (want - drained).min(scratch.len());
        match tokio::time::timeout_at(deadline, stream.read(&mut scratch[..take])).await {
            Ok(Ok(n)) if n > 0 => drained += n,
            // EOF, a read error, or out of time: stop.
            _ => break,
        }
    }
    drained
}

/// Answer a body refused by [`read_post_body_capped`]: write the response,
/// half-close our side (the client sees the whole answer and EOF), then
/// drain what the client is still sending (see [`drain_refused_body`]).
/// The caller then closes the connection (`DispatchOutcome::Done`): the
/// unread rest must never be parsed as the next keep-alive request.
pub(crate) async fn refuse_body_too_large(
    stream: &mut TcpStream,
    refused: &BodyTooLarge,
    status: &str,
    ct: &str,
    body: &str,
) {
    send_response(stream, status, ct, body).await;
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
    drain_refused_body(stream, refused.remaining).await;
}

/// Like [`read_post_body`], but refuses a body over `max` bytes WITHOUT
/// buffering it (prd-ticket-html-brief-v1 H30). Checks `Content-Length`
/// as soon as the head ends; with no `Content-Length` it stops once the
/// bytes past the head exceed `max`. The caller answers with
/// [`refuse_body_too_large`] (413, then drain what the client is still
/// sending) and closes the socket (`DispatchOutcome::Done`): the unread
/// rest of the body must never be parsed as the next keep-alive request.
pub(crate) async fn read_post_body_capped<R>(
    stream: &mut R,
    buf: &mut [u8],
    max: usize,
) -> Result<Vec<u8>, BodyTooLarge>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let body = read_post_body_capped_raw(stream, buf, max).await;
    if let Ok(b) = &body {
        super::pass_gate::note_body(b);
    }
    body
}

async fn read_post_body_capped_raw<R>(
    stream: &mut R,
    buf: &mut [u8],
    max: usize,
) -> Result<Vec<u8>, BodyTooLarge>
where
    R: tokio::io::AsyncRead + Unpin,
{
    // The files gate (`fs_scope`) read it already, under the same cap.
    if let Some(body) = crate::fs_scope::take_body() {
        if body.len() > max {
            return Err(BodyTooLarge { declared: Some(body.len()), read: body.len(), remaining: Some(0) });
        }
        return Ok(body);
    }
    let mut accumulated: Vec<u8> = Vec::new();
    let mut header_end: Option<usize> = None;
    let mut content_length: Option<usize> = None;
    // The request head is capped at 16 KiB by the dispatcher; allow
    // that much before the body cap starts counting.
    const HEAD_SLACK: usize = 16 * 1024;
    loop {
        let n = match stream.read(buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return Ok(Vec::new()),
        };
        accumulated.extend_from_slice(&buf[..n]);
        if header_end.is_none() {
            if let Some(pos) = accumulated.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = Some(pos + 4);
                let headers_str = std::str::from_utf8(&accumulated[..pos]).unwrap_or("");
                content_length = headers_str.lines().find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                });
                if let Some(clen) = content_length {
                    if clen > max {
                        let body_read = accumulated.len() - (pos + 4);
                        return Err(BodyTooLarge {
                            declared: Some(clen),
                            read: accumulated.len(),
                            remaining: Some(clen.saturating_sub(body_read)),
                        });
                    }
                }
            } else if accumulated.len() > HEAD_SLACK + max {
                return Err(BodyTooLarge { declared: None, read: accumulated.len(), remaining: None });
            }
        }
        if let Some(body_start) = header_end {
            match content_length {
                Some(clen) if accumulated.len() >= body_start + clen => {
                    return Ok(accumulated[body_start..body_start + clen].to_vec());
                }
                Some(_) => {}
                None => {
                    if accumulated.len() - body_start > max {
                        return Err(BodyTooLarge { declared: None, read: accumulated.len(), remaining: None });
                    }
                    return Ok(accumulated[body_start..].to_vec());
                }
            }
        }
    }
    match header_end {
        Some(body_start) if accumulated.len() > body_start => Ok(accumulated[body_start..].to_vec()),
        _ => Ok(Vec::new()),
    }
}

// ─────────────────────────────────────────────────────────────────────
// Inline unit tests — pure-logic helpers that gate every connection
// ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── read_post_body_capped (ticket brief H30) ────────────────────

    /// A reader that serves `data` in `chunk`-byte reads and counts how
    /// much was handed out, so the test can prove the body was never
    /// buffered.
    struct CountingReader {
        data: Vec<u8>,
        pos: usize,
        chunk: usize,
    }

    impl tokio::io::AsyncRead for CountingReader {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            out: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let n = self.chunk.min(out.remaining()).min(self.data.len() - self.pos);
            let start = self.pos;
            out.put_slice(&self.data[start..start + n]);
            self.pos += n;
            std::task::Poll::Ready(Ok(()))
        }
    }

    fn request_with_body(declared: usize, body: &[u8]) -> Vec<u8> {
        let mut r = format!(
            "POST /cli/feedback/create?token=t HTTP/1.1\r\nHost: x\r\nContent-Length: {declared}\r\n\r\n"
        )
        .into_bytes();
        r.extend_from_slice(body);
        r
    }

    #[tokio::test]
    async fn capped_reader_refuses_3_mib_before_reading_it() {
        let body = vec![b'x'; 3 * 1024 * 1024];
        let mut reader = CountingReader {
            data: request_with_body(body.len(), &body),
            pos: 0,
            chunk: 4096,
        };
        let mut buf = [0u8; 4096];
        let err = read_post_body_capped(&mut reader, &mut buf, 2 * 1024 * 1024)
            .await
            .expect_err("a 3 MiB body must be refused");
        assert_eq!(err.declared, Some(3 * 1024 * 1024));
        assert!(err.read <= 4096, "read {} bytes; must stop at the head", err.read);
        assert!(reader.pos <= 4096, "reader handed out {} bytes", reader.pos);
    }

    /// After a refusal, the drain reads exactly the declared rest of the
    /// body — nothing of what follows — in small reads, never buffering it.
    #[tokio::test]
    async fn refused_body_is_drained_to_its_declared_end() {
        let body = vec![b'x'; 3 * 1024 * 1024];
        let mut data = request_with_body(body.len(), &body);
        data.extend_from_slice(b"NEXT");
        let mut reader = CountingReader { data, pos: 0, chunk: 4096 };
        let mut buf = [0u8; 4096];
        let err = read_post_body_capped(&mut reader, &mut buf, 1024)
            .await
            .expect_err("over the cap");
        let body_read = err.read - (reader.data.len() - 4 - body.len());
        assert_eq!(err.remaining, Some(body.len() - body_read), "remaining = declared - body bytes read");
        let drained = drain_refused_body(&mut reader, err.remaining).await;
        assert_eq!(drained, body.len() - body_read);
        assert_eq!(reader.pos, reader.data.len() - 4, "the whole body and nothing after it");
    }

    /// The drain stops at its cap, and at EOF when no length was declared.
    #[tokio::test]
    async fn drain_is_capped_and_stops_at_eof() {
        let mut huge = CountingReader { data: vec![0u8; REFUSED_BODY_DRAIN_MAX + 4096], pos: 0, chunk: 1 << 16 };
        assert_eq!(drain_refused_body(&mut huge, Some(usize::MAX)).await, REFUSED_BODY_DRAIN_MAX);
        assert_eq!(huge.pos, REFUSED_BODY_DRAIN_MAX, "never reads past the cap");
        let mut short = CountingReader { data: vec![0u8; 1000], pos: 0, chunk: 64 };
        assert_eq!(drain_refused_body(&mut short, None).await, 1000, "no length: read to EOF");
    }

    /// A client that stops sending does not hold the drain past its timeout.
    #[tokio::test(start_paused = true)]
    async fn drain_gives_up_after_its_timeout() {
        let (mut quiet, _keep_open) = tokio::io::duplex(64);
        let started = tokio::time::Instant::now();
        assert_eq!(drain_refused_body(&mut quiet, Some(1_000_000)).await, 0);
        assert!(started.elapsed() >= REFUSED_BODY_DRAIN_TIMEOUT, "waited {:?}", started.elapsed());
    }

    #[tokio::test]
    async fn capped_reader_returns_a_body_under_the_cap() {
        let body = br#"{"title":"x"}"#;
        let mut reader = CountingReader {
            data: request_with_body(body.len(), body),
            pos: 0,
            chunk: 7,
        };
        let mut buf = [0u8; 4096];
        let got = read_post_body_capped(&mut reader, &mut buf, 2 * 1024 * 1024)
            .await
            .expect("small body is read");
        assert_eq!(got, body.to_vec());
    }

    #[tokio::test]
    async fn capped_reader_refuses_a_body_with_no_length_over_the_cap() {
        let mut data = b"POST /x HTTP/1.1\r\nHost: x\r\n\r\n".to_vec();
        data.extend(vec![b'y'; 200]);
        let mut reader = CountingReader { data, pos: 0, chunk: 1 << 20 };
        let mut buf = [0u8; 1 << 20];
        let err = read_post_body_capped(&mut reader, &mut buf, 100)
            .await
            .expect_err("no Content-Length + over the cap is refused");
        assert_eq!(err.declared, None);
    }

    // ── ct_eq_token: constant-time owner-token compare ──────────────

    #[test]
    fn ct_eq_token_matches_identical() {
        assert!(ct_eq_token("abc123", "abc123"));
    }

    #[test]
    fn ct_eq_token_rejects_differing_same_length() {
        assert!(!ct_eq_token("abc123", "abc124"));
    }

    #[test]
    fn ct_eq_token_rejects_differing_length() {
        // Length mismatch can never be equal (length is not secret).
        assert!(!ct_eq_token("abc", "abc123"));
        assert!(!ct_eq_token("abc123", "abc"));
    }

    #[test]
    fn ct_eq_token_rejects_empty_vs_nonempty() {
        assert!(!ct_eq_token("", "abc123"));
        assert!(!ct_eq_token("abc123", ""));
        // Two empties ARE equal — callers gate empties separately before this.
        assert!(ct_eq_token("", ""));
    }

    #[test]
    fn ct_eq_token_is_case_sensitive() {
        assert!(!ct_eq_token("ABC123", "abc123"));
    }

    // ── token_ok: auth gate ─────────────────────────────────────────

    #[test]
    fn token_ok_accepts_matching_token() {
        assert!(token_ok("token=abc123", "abc123"));
    }

    #[test]
    fn token_ok_rejects_mismatched_token() {
        assert!(!token_ok("token=wrong", "abc123"));
    }

    #[test]
    fn token_ok_rejects_missing_token_param() {
        // Other params present but no `token=` key.
        assert!(!token_ok("project_path=/tmp/foo&name=bar", "abc123"));
    }

    #[test]
    fn token_ok_rejects_empty_query() {
        assert!(!token_ok("", "abc123"));
    }

    #[test]
    fn token_ok_rejects_empty_token_value_when_expected_nonempty() {
        // `token=` with no value should not slip through against a
        // non-empty expected token.
        assert!(!token_ok("token=", "abc123"));
    }

    #[test]
    fn token_ok_finds_token_among_multiple_params() {
        // Token may appear anywhere in the query string — the loop
        // must keep walking past earlier params.
        let q = "project_path=/tmp/foo&name=bar&token=abc123&extra=baz";
        assert!(token_ok(q, "abc123"));
    }

    #[test]
    fn a_repeated_token_is_no_token() {
        // A query that names `token` twice has no token for any reader
        // (the dispatcher refuses it before the gates anyway).
        assert!(!token_ok("token=first&token=second", "first"));
        assert!(!token_ok("token=first&token=second", "second"));
        assert_eq!(extract_token("token=first&token=second"), None);
        assert_eq!(extract_token("token=a&token"), None, "a bare key counts");
        assert_eq!(extract_token("x=1&token=a"), Some("a"));
        assert_eq!(extract_token("tokens=a&mytoken=b"), None, "only the key token");
    }

    #[test]
    fn repeated_security_parameters_are_refused() {
        for key in SECURITY_KEYS {
            let q = format!("{key}=a&x=1&{key}=b");
            assert_eq!(repeated_security_key(&q), Some(*key), "{q}");
            assert_eq!(repeated_security_key(&format!("{key}&{key}=b")), Some(*key), "a bare key counts: {key}");
            assert_eq!(repeated_security_key(&format!("{key}=a&x=1&x=2")), None, "other keys may repeat: {key}");
        }
        assert_eq!(repeated_security_key(""), None);
        assert_eq!(repeated_security_key("project=/a&project=/b"), None, "the k2 CLI's own project= then a verb's");
        assert_eq!(repeated_security_key("token=a&session=b&id=c&workspace=d&agent=e&pass=f"), None);
        let body: serde_json::Value = serde_json::from_str(&repeated_key_body("token")).unwrap();
        assert_eq!(body["error"]["code"], "usage");
    }

    #[test]
    fn token_ok_never_accepts_skin_k2skn_prefix() {
        // Skin passes are a third class. They must not ride token_ok
        // (grid, settings, spawn, …) — overlay/thread opt in separately.
        assert!(!token_ok("token=k2skn_not-a-real-skin-pass", "owner-token"));
        assert!(!k2_core::skin::is_skin_token("k2sk_integrator"));
        assert!(k2_core::skin::is_skin_token("k2skn_guest"));
    }

    #[test]
    fn token_ok_is_case_sensitive() {
        // Tokens are random hex, but if the field name's case ever
        // shifts the auth gate must fail closed (no match means no
        // entry). `Token=` is not equivalent to `token=`.
        assert!(!token_ok("Token=abc123", "abc123"));
    }

    // ── extract_bearer + Bearer-then-query precedence (COMPAT-58) ───

    #[test]
    fn extract_bearer_reads_authorization_header() {
        let head = "POST /hook/complete HTTP/1.1\r\nAuthorization: Bearer abc.def\r\n\r\n";
        assert_eq!(extract_bearer(head), Some("abc.def"));
    }

    #[test]
    fn extract_bearer_scheme_is_case_insensitive_credential_is_not() {
        // Scheme casing must not matter (RFC 9110 §5.6)…
        assert_eq!(
            extract_bearer("GET / HTTP/1.1\r\nAuthorization: bearer Tok123\r\n"),
            Some("Tok123"),
        );
        // …but the credential is returned verbatim (case preserved).
        assert_eq!(
            extract_bearer("GET / HTTP/1.1\r\nAUTHORIZATION: BEARER Tok123\r\n"),
            Some("Tok123"),
        );
    }

    #[test]
    fn extract_bearer_ignores_non_bearer_and_absent() {
        assert_eq!(
            extract_bearer("GET / HTTP/1.1\r\nAuthorization: Basic dXNlcg==\r\n"),
            None,
        );
        assert_eq!(extract_bearer("GET / HTTP/1.1\r\nHost: x\r\n"), None);
        // Bearer with no credential → None (don't authorize an empty token).
        assert_eq!(extract_bearer("GET / HTTP/1.1\r\nAuthorization: Bearer \r\n"), None);
    }

    // ── Hosted web cookie auth helpers (PRD §2.3 / §9.2) ────────────

    #[test]
    fn extract_session_cookie_reads_k2_session() {
        let head = "GET /cli/auth/whoami HTTP/1.1\r\n\
                    Host: x\r\n\
                    Cookie: theme=dark; k2_session=sessdeadbeef; other=1\r\n\r\n";
        assert_eq!(extract_session_cookie(head, false), Some("sessdeadbeef"));
        assert_eq!(extract_session_cookie(head, true), Some("sessdeadbeef"), "the legacy window is open");
    }

    // ── 0.47.0 E5: `__Host-` session cookies ─────────────────────────

    /// The `__Host-` name wins over the plain one; the plain one counts
    /// only without it, on plain http always, on https while the legacy
    /// window is open. A body line never passes for a Cookie header.
    #[test]
    fn host_prefixed_session_cookie_wins_and_the_plain_name_is_the_fallback() {
        let both = "GET / HTTP/1.1\r\nCookie: k2_session=old; __Host-k2_session=mine\r\n\r\n";
        for secure in [false, true] {
            for window in [false, true] {
                assert_eq!(
                    read_session_cookie(both, SESSION_COOKIE_NAME, PLAIN_SESSION_COOKIE_NAME, secure, window),
                    Some("mine"),
                    "secure={secure} window={window}"
                );
            }
        }
        let plain = "GET / HTTP/1.1\r\nCookie: k2_session=old\r\n\r\n";
        let read = |secure, window| read_session_cookie(plain, SESSION_COOKIE_NAME, PLAIN_SESSION_COOKIE_NAME, secure, window);
        assert_eq!(read(false, false), Some("old"), "plain http keeps the plain name for good");
        assert_eq!(read(false, true), Some("old"));
        assert_eq!(read(true, true), Some("old"), "https, window open: a 0.46.x cookie still signs in");
        assert_eq!(read(true, false), None, "https, window closed: the plain name is ignored");
        let body = "POST / HTTP/1.1\r\nHost: x\r\n\r\nCookie: __Host-k2_session=from-the-body\r\n";
        assert_eq!(extract_session_cookie(body, true), None, "a body line is not a header");
        let skin = "GET / HTTP/1.1\r\nCookie: k2_skin_session=old; __Host-k2_skin_session=k2skn_mine\r\n\r\n";
        assert_eq!(extract_skin_session_cookie(skin, true), Some("k2skn_mine"));
    }

    /// Over https the session cookies are `__Host-` named, `Secure`,
    /// `Path=/` and carry no `Domain` (a browser refuses a `__Host-`
    /// cookie otherwise); over plain http, the plain name without `Secure`.
    #[test]
    fn session_cookies_over_https_are_host_only() {
        for (v, name) in [
            (session_cookie_set_value("tok", true, 60), "__Host-k2_session=tok;"),
            (skin_session_cookie_set_value("k2skn_t", true, 60), "__Host-k2_skin_session=k2skn_t;"),
        ] {
            assert!(v.starts_with(name), "{v}");
            assert!(v.contains("; Secure") && v.contains("; Path=/;") && v.contains("HttpOnly"), "{v}");
            assert!(!v.to_ascii_lowercase().contains("domain"), "{v}");
        }
        for (v, name) in [
            (session_cookie_set_value("tok", false, 60), "k2_session=tok;"),
            (skin_session_cookie_set_value("k2skn_t", false, 60), "k2_skin_session=k2skn_t;"),
        ] {
            assert!(v.starts_with(name) && !v.contains("Secure"), "{v}");
        }
        // A logout over https clears both names; over plain http, the plain one.
        let https = session_cookie_clear_lines(true);
        assert_eq!(https.matches("Set-Cookie: ").count(), 2, "{https}");
        assert!(https.contains("Set-Cookie: __Host-k2_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0; Secure\r\n"), "{https}");
        assert!(https.contains("Set-Cookie: k2_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0; Secure\r\n"), "{https}");
        let plain = skin_session_cookie_clear_lines(false);
        assert_eq!(plain, "Set-Cookie: k2_skin_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0\r\n");
        let skin_https = skin_session_cookie_clear_lines(true);
        assert!(skin_https.contains("__Host-k2_skin_session=;") && skin_https.contains("Set-Cookie: k2_skin_session=;"), "{skin_https}");
    }

    /// Agent Isolation review R3: a JSON body merged into the params never
    /// sets the credential, whatever else it sets.
    #[test]
    fn a_json_body_never_sets_the_token() {
        let mut params = std::collections::HashMap::new();
        params.insert("token".to_string(), "from-the-query".to_string());
        merge_json_object_params(&mut params, br#"{"token":"sid.secret","project":"A","enabled":true}"#);
        assert_eq!(params.get("token").map(String::as_str), Some("from-the-query"));
        assert_eq!((params["project"].as_str(), params["enabled"].as_str()), ("A", "true"));
        let mut empty = std::collections::HashMap::new();
        merge_json_object_params(&mut empty, br#"{"token":"sid.secret"}"#);
        assert!(!empty.contains_key("token"), "{empty:?}");
    }

    #[test]
    fn extract_session_cookie_absent_or_empty() {
        assert_eq!(
            extract_session_cookie("GET / HTTP/1.1\r\nCookie: theme=dark\r\n", true),
            None
        );
        assert_eq!(
            extract_session_cookie("GET / HTTP/1.1\r\nCookie: k2_session=\r\n", true),
            None
        );
        assert_eq!(
            extract_session_cookie("GET / HTTP/1.1\r\nCookie: __Host-k2_session=\r\n", true),
            None
        );
        assert_eq!(extract_session_cookie("GET / HTTP/1.1\r\nHost: x\r\n", true), None);
    }

    #[test]
    fn effective_auth_query_prefers_bearer_then_query_then_cookie() {
        // Bearer wins over query + cookie.
        let (q, cookie_only) = effective_auth_query(
            "token=QVAL&foo=1",
            "GET / HTTP/1.1\r\nAuthorization: Bearer BVAL\r\nCookie: k2_session=CVAL\r\n",
            true,
        );
        assert_eq!(q, "token=BVAL&foo=1");
        assert!(!cookie_only);

        // Query wins over cookie when no Bearer.
        let (q, cookie_only) = effective_auth_query(
            "token=QVAL",
            "GET / HTTP/1.1\r\nCookie: k2_session=CVAL\r\n",
            true,
        );
        assert_eq!(q, "token=QVAL");
        assert!(!cookie_only);

        // Cookie alone → inject token= + cookie_only.
        let (q, cookie_only) = effective_auth_query(
            "foo=1",
            "GET / HTTP/1.1\r\nCookie: k2_session=CVAL\r\n",
            true,
        );
        assert_eq!(q, "token=CVAL&foo=1");
        assert!(cookie_only);

        // The `__Host-` cookie wins over a plain-named one beside it.
        let (q, cookie_only) = effective_auth_query(
            "",
            "GET / HTTP/1.1\r\nCookie: k2_session=OLD; __Host-k2_session=MINE\r\n",
            true,
        );
        assert_eq!(q, "token=MINE");
        assert!(cookie_only);

        // Nothing → empty query, not cookie_only.
        let (q, cookie_only) = effective_auth_query("", "GET / HTTP/1.1\r\nHost: x\r\n", true);
        assert_eq!(q, "");
        assert!(!cookie_only);
    }

    #[test]
    fn session_cookie_set_omits_secure_on_plain_http_includes_on_https() {
        let plain = session_cookie_set_value("tok123", false, 3600);
        assert!(plain.contains("k2_session=tok123"));
        assert!(plain.contains("HttpOnly"));
        assert!(plain.contains("SameSite=Strict"));
        assert!(plain.contains("Path=/"));
        assert!(plain.contains("Max-Age=3600"));
        assert!(
            !plain.contains("Secure"),
            "Secure must be omitted for loopback HTTP dev: {plain}"
        );

        let https = session_cookie_set_value("tok123", true, 3600);
        assert!(
            https.contains("Secure"),
            "Secure required when request is HTTPS: {https}"
        );
    }

    // ── 0.44.4 cookie Origin gate ────────────────────────────────────

    /// The gate as a loopback caller (a local proxy) sees it: forwarded
    /// headers count there, as before 0.46.20. The tunnel's rule is in
    /// `routes::forwarded_tests`.
    fn origin_gate(cookie_only: bool, head: &str) -> &'static str {
        origin_gate_for(cookie_only, head, Some("rosita"))
    }

    /// [`origin_gate`] on a box whose tunnel label is `own_label`; the
    /// method is the request line's.
    fn origin_gate_for(cookie_only: bool, head: &str, own_label: Option<&str>) -> &'static str {
        let lo = Some(std::net::IpAddr::from([127, 0, 0, 1]));
        let facts = crate::routes::forwarded::Facts::new(crate::routes::dispatcher::Ingress::Loopback, lo, &[]);
        let method = head.split_whitespace().next().expect("a request line");
        match cookie_origin_gate(cookie_only, method, head, &facts, own_label) {
            None => "pass",
            Some(r) => {
                assert_eq!(r.status, "403 Forbidden");
                let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
                assert_eq!(v["error"], "origin_refused", "{}", r.body);
                "403"
            }
        }
    }

    #[test]
    fn cookie_origin_gate_refuses_foreign_origins_on_every_method_and_ws() {
        let foreign = "Origin: https://evil.k2.dev\r\n";
        for (method, path, extra) in [
            ("GET", "/cli/terminal/write?id=x&message=y", ""),
            ("GET", "/cli/sessions/events?path=", "Upgrade: websocket\r\nConnection: Upgrade\r\n"),
            ("POST", "/cli/thread/post", "X-K2-Client: web\r\n"),
            ("GET", "/events", "Upgrade: websocket\r\n"),
        ] {
            let head = format!(
                "{method} {path} HTTP/1.1\r\nHost: rosita.k2.dev\r\nX-Forwarded-Proto: https\r\n{foreign}{extra}"
            );
            assert_eq!(origin_gate(true, &head), "403", "{method} {path}");
            // Bearer / ?token= callers never reach the gate.
            assert_eq!(origin_gate(false, &head), "pass", "{method} {path} token caller");
        }
        // Sec-Fetch-Site without Origin: only same-origin / none pass.
        for (sfs, want) in [
            ("same-origin", "pass"),
            ("none", "pass"),
            ("same-site", "403"),
            ("cross-site", "403"),
        ] {
            let head = format!("GET /cli/projects/list HTTP/1.1\r\nHost: x.k2.dev\r\nSec-Fetch-Site: {sfs}\r\n");
            assert_eq!(origin_gate(true, &head), want, "{sfs}");
        }
        // Neither header on a read: not a browser → pass (documented decision).
        assert_eq!(origin_gate(true, "GET /cli/projects/list HTTP/1.1\r\nHost: x.k2.dev\r\n"), "pass");
    }

    /// E5: a state-changing request that rides a cookie needs an Origin.
    /// Without one it is refused, whatever `Sec-Fetch-Site` says; a read
    /// keeps the documented rule.
    #[test]
    fn a_cookie_write_without_an_origin_is_refused() {
        for method in ["POST", "PUT", "PATCH", "DELETE", "post"] {
            for extra in ["", "Sec-Fetch-Site: same-origin\r\n", "X-K2-Client: web\r\n"] {
                let head = format!("{method} /cli/thread/post HTTP/1.1\r\nHost: rosita.k2.dev\r\n{extra}");
                assert_eq!(origin_gate(true, &head), "403", "{method} {extra:?}");
                assert_eq!(origin_gate(false, &head), "pass", "{method}: a token caller never reaches the gate");
            }
            let own = format!("{method} /cli/thread/post HTTP/1.1\r\nHost: 127.0.0.1:38471\r\nOrigin: http://127.0.0.1:38471\r\n");
            assert_eq!(origin_gate(true, &own), "pass", "{method} with its own Origin");
        }
        for method in ["GET", "HEAD", "OPTIONS"] {
            let head = format!("{method} /cli/projects/list HTTP/1.1\r\nHost: rosita.k2.dev\r\n");
            assert_eq!(origin_gate(true, &head), "pass", "{method}");
        }
    }

    /// E5: the hosted web client's edge origin counts only for this box's
    /// own label: the edge host the page was served on, exactly.
    #[test]
    fn the_web_client_origin_counts_only_for_this_box_s_own_label() {
        let (zone, app) = (k2_core::hosts::ZONE, k2_core::hosts::APP_ZONE);
        let head = format!("POST /cli/thread/post HTTP/1.1\r\nHost: rosita.{zone}\r\nOrigin: https://rosita.{app}\r\n");
        assert_eq!(origin_gate_for(true, &head, Some("rosita")), "pass");
        assert_eq!(origin_gate_for(true, &head, Some(" Rosita ")), "pass", "the label as tunnel config spells it");
        assert_eq!(origin_gate_for(true, &head, Some("mallory")), "403", "another box's label");
        assert_eq!(origin_gate_for(true, &head, None), "403", "a box with no tunnel label");
        // Same origin never needed the label.
        let same = format!("POST /cli/thread/post HTTP/1.1\r\nHost: rosita.{zone}\r\nOrigin: https://rosita.{zone}\r\n");
        assert_eq!(origin_gate_for(true, &same, None), "pass");
    }

    /// The hosted web client's origin follows the Host's own zone: Host
    /// `<label>.<zone>` takes Origin `https://<label>.app.<zone>` only (the
    /// brand's `zones.app` for its box zone). Brand k2: rosita.k2.dev ↔
    /// rosita.app.k2.dev, as before; brand k5: rosita.k5.dev ↔
    /// rosita.app.k5.dev, and a box taken over from K2 that keeps its k2.dev
    /// name: rosita.k2.dev ↔ rosita.app.k2.dev. Another zone's edge, or a
    /// another label's, is refused; a partner, its own zones.
    #[test]
    fn brand_rule_the_web_client_origin_is_the_brand_s_own_app_zone() {
        let (zone, app) = (k2_core::hosts::ZONE, k2_core::hosts::APP_ZONE);
        let cases: Vec<(String, String, &str)> = vec![
            (format!("Host: rosita.{zone}\r\n"), format!("https://rosita.{app}"), "pass"),
            (format!("Host: rosita.{zone}:443\r\n"), format!("https://rosita.{app}"), "pass"),
            (format!("Host: rosita.{zone}\r\n"), format!("https://mallory.{app}"), "403"),
            (format!("Host: rosita.{zone}\r\n"), format!("http://rosita.{app}"), "403"),
        ];
        for (host, origin, want) in &cases {
            let head = format!("POST /cli/thread/post HTTP/1.1\r\n{host}Origin: {origin}\r\n");
            assert_eq!(origin_gate(true, &head), *want, "Origin {origin:?} with {host:?}");
        }
        let k5: &[(&str, &str, &str)] = &[
            ("Host: rosita.k5.dev\r\n", "https://rosita.app.k5.dev", "pass"),
            ("Host: rosita.k5.dev\r\n", "https://rosita.app.k2.dev", "403"),
            ("Host: rosita.k5.dev\r\n", "https://mallory.app.k5.dev", "403"),
            ("Host: rosita.k2.dev\r\n", "https://rosita.app.k2.dev", "pass"),
            ("Host: rosita.k2.dev\r\n", "https://rosita.app.k5.dev", "403"),
            ("Host: rosita.k2.dev\r\n", "https://mallory.app.k2.dev", "403"),
        ];
        let k2: &[(&str, &str, &str)] = &[
            ("Host: rosita.k2.dev\r\n", "https://rosita.app.k2.dev", "pass"),
            ("Host: rosita.k2.dev\r\n", "https://rosita.app.k5.dev", "403"),
            ("Host: rosita.k5.dev\r\n", "https://rosita.app.k5.dev", "pass"),
            ("Host: rosita.k5.dev\r\n", "https://rosita.app.k2.dev", "403"),
            ("Host: rosita.k5.dev\r\n", "https://mallory.app.k5.dev", "403"),
        ];
        let pinned = match k2_core::brand::BRAND_ID {
            "k5" => k5,
            "k2" => k2,
            _ => &[],
        };
        for (host, origin, want) in pinned {
            let head = format!("POST /cli/thread/post HTTP/1.1\r\n{host}Origin: {origin}\r\n");
            assert_eq!(origin_gate(true, &head), *want, "Origin {origin:?} with {host:?}");
        }
    }

    /// The own-label edge rule takes the zone from the Host, never a fixed
    /// k5.dev or k2.dev: every box zone of this brand, own label only.
    #[test]
    fn the_own_edge_follows_the_hosts_zone() {
        for zone in k2_core::hosts::BOX_NAME_ZONES {
            let want = if *zone == k2_core::hosts::PRIMARY_ZONE {
                format!("rosita.{}", k2_core::hosts::APP_ZONE)
            } else {
                format!("rosita.app.{zone}")
            };
            assert_eq!(own_edge_authority(&format!("rosita.{zone}"), Some("rosita")).as_deref(), Some(want.as_str()), "{zone}");
            assert_eq!(own_edge_authority(&format!("Rosita.{}.", zone.to_ascii_uppercase()), Some(" ROSITA ")).as_deref(), Some(want.as_str()));
            assert_eq!(own_edge_authority(&format!("mallory.{zone}"), Some("rosita")), None, "another label in {zone}");
            assert_eq!(own_edge_authority(&format!("a.rosita.{zone}"), Some("rosita")), None, "nested");
            assert_eq!(own_edge_authority(&format!("rosita.{zone}"), None), None, "no tunnel label");
            assert_eq!(own_edge_authority(&format!("app.{zone}"), Some("app")), None, "the edge's own name");
            let head = format!("POST /cli/thread/post HTTP/1.1\r\nHost: rosita.{zone}\r\nOrigin: https://{want}\r\n");
            assert_eq!(origin_gate(true, &head), "pass", "{head}");
            let http = format!("POST /cli/thread/post HTTP/1.1\r\nHost: rosita.{zone}\r\nOrigin: http://{want}\r\n");
            assert_eq!(origin_gate(true, &http), "403", "{http}");
            let theirs = format!("POST /cli/thread/post HTTP/1.1\r\nHost: rosita.{zone}\r\nOrigin: https://rosita.app.{zone}.example.com\r\n");
            assert_eq!(origin_gate(true, &theirs), "403", "{theirs}");
        }
        assert_eq!(own_edge_authority("rosita.example.com", Some("rosita")), None, "no box zone");
    }

    /// Ruling 6: the desktop app's origins are an exact list, never a
    /// pattern: a longer, shorter or other-port spelling is not one of them.
    #[test]
    fn the_desktop_origins_are_an_exact_list() {
        let at = |origin: &str| {
            let head = format!("POST /cli/thread/post HTTP/1.1\r\nHost: 127.0.0.1:45123\r\nOrigin: {origin}\r\n");
            origin_gate(true, &head)
        };
        for o in TAURI_ORIGINS {
            assert_eq!(at(o), "pass", "{o}");
        }
        for o in [
            "tauri://localhost.example.com",
            "tauri://localhost:1420",
            "tauri://localhost/",
            "tauri://a.localhost",
            "tauri://localhos",
            "http://tauri.localhost:8080",
            "https://a.tauri.localhost",
            "https://tauri.localhost.example.com",
            "http://tauri.localhost.",
            "capacitor://localhost",
        ] {
            assert_eq!(at(o), "403", "{o}");
        }
    }

    #[test]
    fn cookie_origin_gate_allows_the_daemons_own_origins() {
        // Brand k2's hosts, spelled out; every brand's own zones are
        // brand_rule_the_web_client_origin_is_the_brand_s_own_app_zone's.
        if k2_core::brand::BRAND_ID != "k2" {
            return;
        }
        let cases: &[(&str, &str, &str)] = &[
            // (Host + extra headers, Origin, want)
            // Hosted web client through the edge Worker.
            ("Host: rosita.k2.dev\r\nX-Forwarded-Proto: https\r\n", "https://rosita.app.k2.dev", "pass"),
            ("Host: rosita.k2.dev:443\r\n", "https://rosita.app.k2.dev", "pass"),
            // Another customer's app host is refused.
            ("Host: rosita.k2.dev\r\n", "https://mallory.app.k2.dev", "403"),
            ("Host: rosita.k2.dev\r\n", "https://evil.rosita.k2.dev", "403"),
            // Same origin (front door, custom domain, Worker X-Forwarded-Host).
            ("Host: skin.rosita.k2.dev\r\n", "https://skin.rosita.k2.dev", "pass"),
            ("Host: app.customer.com\r\n", "https://app.customer.com", "pass"),
            ("Host: app.customer.com:443\r\n", "https://app.customer.com", "pass"),
            ("Host: rosita.k2.dev\r\nX-Forwarded-Host: rosita.app.k2.dev\r\n", "https://rosita.app.k2.dev", "pass"),
            // Loopback / LAN dev over plain http.
            ("Host: 127.0.0.1:38471\r\n", "http://127.0.0.1:38471", "pass"),
            ("Host: 127.0.0.1:38471\r\n", "http://127.0.0.1:5173", "403"),
            ("Host: 192.168.1.20:38471\r\n", "http://192.168.1.20:38471", "pass"),
            // http Origin on an https request, or on a k2.dev host.
            ("Host: app.customer.com\r\nX-Forwarded-Proto: https\r\n", "http://app.customer.com", "403"),
            ("Host: rosita.k2.dev\r\n", "http://rosita.k2.dev", "403"),
            // Trailing-dot Host does not match the dotless Origin.
            ("Host: rosita.k2.dev.\r\n", "https://rosita.k2.dev", "403"),
            // Tauri desktop webview.
            ("Host: 127.0.0.1:45123\r\n", "tauri://localhost", "pass"),
            ("Host: 127.0.0.1:45123\r\n", "http://tauri.localhost", "pass"),
            ("Host: rosita.k2.dev\r\n", "https://tauri.localhost", "pass"),
            // Malformed / opaque.
            ("Host: rosita.k2.dev\r\n", "null", "403"),
            ("Host: rosita.k2.dev\r\n", "https://rosita.k2.dev/path", "403"),
            ("Host: rosita.k2.dev\r\n", "", "403"),
        ];
        for (host_lines, origin, want) in cases {
            let head = format!("POST /cli/thread/post HTTP/1.1\r\n{host_lines}Origin: {origin}\r\n");
            assert_eq!(origin_gate(true, &head), *want, "Origin {origin:?} with {host_lines:?}");
        }
        // Several Origin headers → refused even if one matches.
        let two = "POST /x HTTP/1.1\r\nHost: a.k2.dev\r\nOrigin: https://a.k2.dev\r\nOrigin: https://evil.k2.dev\r\n";
        assert_eq!(origin_gate(true, two), "403");
        // An Origin smuggled in the body never counts: the head has a
        // foreign Origin, the body a matching one → still refused.
        let smuggle = "POST /x HTTP/1.1\r\nHost: a.k2.dev\r\nOrigin: https://evil.k2.dev\r\n\r\nOrigin: https://a.k2.dev\r\n";
        assert_eq!(origin_gate(true, smuggle), "403");
        // And a body Origin is not an Origin: the write has none (E5: refused).
        let body_only = "POST /x HTTP/1.1\r\nHost: a.k2.dev\r\n\r\nOrigin: https://a.k2.dev\r\n";
        assert_eq!(origin_gate(true, body_only), "403");
        let read_body_only = "GET /x HTTP/1.1\r\nHost: a.k2.dev\r\n\r\nOrigin: https://other.k2.dev\r\n";
        assert_eq!(origin_gate(true, read_body_only), "pass", "a body Origin never refuses a read");
    }

    #[test]
    fn cookie_csrf_gate_blocks_cookie_only_post_without_web_header() {
        let r = cookie_csrf_gate(
            "POST",
            "/cli/auth/logout",
            true,
            "POST /cli/auth/logout HTTP/1.1\r\nHost: x\r\n",
        );
        assert!(r.is_some(), "cookie-only POST without CSRF header → 403");
        assert_eq!(r.unwrap().status, "403 Forbidden");

        // With X-K2-Client: web → allow.
        assert!(cookie_csrf_gate(
            "POST",
            "/cli/auth/logout",
            true,
            "POST /cli/auth/logout HTTP/1.1\r\nX-K2-Client: web\r\n",
        )
        .is_none());

        // X-K2-CSRF alternate also works.
        assert!(cookie_csrf_gate(
            "POST",
            "/cli/auth/logout",
            true,
            "POST /cli/auth/logout HTTP/1.1\r\nX-K2-CSRF: web\r\n",
        )
        .is_none());

        // GET (WS upgrade path) is not header-gated; the Origin gate
        // (`cookie_origin_gate`) covers it instead.
        assert!(cookie_csrf_gate(
            "GET",
            "/cli/sessions/events",
            true,
            "GET /cli/sessions/events HTTP/1.1\r\n",
        )
        .is_none());

        // 0.44.4: every non-GET/HEAD/OPTIONS method and every path.
        for m in ["PUT", "PATCH", "DELETE", "PROPFIND"] {
            let r = cookie_csrf_gate(m, "/cli/auth/logout", true, "X /cli/auth/logout HTTP/1.1\r\n");
            assert_eq!(r.expect("non-GET method is gated").status, "403 Forbidden", "{m}");
        }
        let v1 = cookie_csrf_gate("POST", "/v1/sandboxes", true, "POST /v1/sandboxes HTTP/1.1\r\n");
        assert_eq!(v1.expect("non-/cli path is gated too").status, "403 Forbidden");
        // A body line that looks like the header does not count.
        let smuggled = cookie_csrf_gate(
            "POST",
            "/cli/thread/post",
            true,
            "POST /cli/thread/post HTTP/1.1\r\nHost: x\r\nContent-Type: text/plain\r\n\r\nX-K2-Client: web\r\n",
        );
        assert_eq!(smuggled.expect("body header smuggle refused").status, "403 Forbidden");

        // Query-token auth (cookie_only=false) never CSRF-gated.
        assert!(cookie_csrf_gate(
            "POST",
            "/cli/auth/logout",
            false,
            "POST /cli/auth/logout HTTP/1.1\r\n",
        )
        .is_none());

        // Public login exempt even if cookie_only.
        assert!(cookie_csrf_gate(
            "POST",
            "/cli/auth/login",
            true,
            "POST /cli/auth/login HTTP/1.1\r\n",
        )
        .is_none());

        assert!(cookie_csrf_gate(
            "POST",
            "/cli/skin/login",
            true,
            "POST /cli/skin/login HTTP/1.1\r\n",
        )
        .is_none());
        assert!(cookie_csrf_gate(
            "POST",
            "/cli/skin/logout",
            true,
            "POST /cli/skin/logout HTTP/1.1\r\n",
        )
        .is_none());
        assert!(cookie_csrf_gate(
            "POST",
            "/cli/skin/password/reset",
            true,
            "POST /cli/skin/password/reset HTTP/1.1\r\n",
        )
        .is_none());
        let change = cookie_csrf_gate(
            "POST",
            "/cli/skin/password/change",
            true,
            "POST /cli/skin/password/change HTTP/1.1\r\n",
        );
        assert!(change.is_some(), "change is session-authed; CSRF required");
        assert_eq!(change.unwrap().status, "403 Forbidden");
        let users_email = cookie_csrf_gate(
            "POST",
            "/cli/skin/users/email",
            true,
            "POST /cli/skin/users/email HTTP/1.1\r\n",
        );
        assert!(
            users_email.is_some(),
            "users/email is roster mutate; CSRF required"
        );
        assert_eq!(users_email.unwrap().status, "403 Forbidden");
        let users_full_name = cookie_csrf_gate(
            "POST",
            "/cli/skin/users/full-name",
            true,
            "POST /cli/skin/users/full-name HTTP/1.1\r\n",
        );
        assert!(
            users_full_name.is_some(),
            "users/full-name is roster mutate; CSRF required"
        );
        assert_eq!(users_full_name.unwrap().status, "403 Forbidden");
        let users_agent = cookie_csrf_gate(
            "POST",
            "/cli/skin/users/agent",
            true,
            "POST /cli/skin/users/agent HTTP/1.1\r\n",
        );
        assert_eq!(
            users_agent.expect("users/agent is roster mutate; CSRF required").status,
            "403 Forbidden"
        );
        let grants = cookie_csrf_gate(
            "POST",
            "/cli/skin/grants",
            true,
            "POST /cli/skin/grants HTTP/1.1\r\n",
        );
        assert!(
            grants.is_some(),
            "grants create is owner mutate; CSRF required"
        );
        assert_eq!(grants.unwrap().status, "403 Forbidden");
        let grants_delete = cookie_csrf_gate(
            "POST",
            "/cli/skin/grants/delete",
            true,
            "POST /cli/skin/grants/delete HTTP/1.1\r\n",
        );
        assert!(
            grants_delete.is_some(),
            "grants delete is owner mutate; CSRF required"
        );
        assert_eq!(grants_delete.unwrap().status, "403 Forbidden");
    }

    #[test]
    fn effective_auth_query_skin_host_folds_skin_cookie_not_connect() {
        let skin = "GET /cli/thread HTTP/1.1\r\nHost: skin.rosita.k2.dev\r\nCookie: k2_skin_session=k2skn_abc; k2_session=connecttok\r\n";
        let (q, cookie_only) = effective_auth_query("", skin, true);
        assert_eq!(q, "token=k2skn_abc");
        assert!(cookie_only);

        // Connect cookie alone on Skin Host is ignored (not a skin pass).
        let connect_only = "GET /cli/thread HTTP/1.1\r\nHost: skin.rosita.k2.dev\r\nCookie: k2_session=connecttok\r\n";
        let (q, cookie_only) = effective_auth_query("", connect_only, true);
        assert_eq!(q, "");
        assert!(!cookie_only);

        // Operator Host folds Connect, ignores skin cookie.
        let op = "GET /cli/thread HTTP/1.1\r\nHost: rosita.k2.dev\r\nCookie: k2_skin_session=k2skn_abc; k2_session=connecttok\r\n";
        let (q, cookie_only) = effective_auth_query("", op, true);
        assert_eq!(q, "token=connecttok");
        assert!(cookie_only);

        let op_skin_only = "GET /cli/thread HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: k2_skin_session=k2skn_abc\r\n";
        let (q, cookie_only) = effective_auth_query("", op_skin_only, true);
        assert_eq!(q, "");
        assert!(!cookie_only);
    }

    #[test]
    fn app_sign_in_sets_the_plain_name_too_only_over_https_in_the_window() {
        let lines = |secure: bool, open: bool| -> Vec<String> {
            skin_session_cookie_set_lines("k2skn_t", secure, 60, open)
                .split("\r\n")
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        };
        let open = lines(true, true);
        assert_eq!(open.len(), 2, "{open:?}");
        assert!(open[0].starts_with("Set-Cookie: __Host-k2_skin_session=k2skn_t;"), "{open:?}");
        assert!(open[1].starts_with("Set-Cookie: k2_skin_session=k2skn_t;"), "{open:?}");
        for l in &open {
            assert!(l.contains("HttpOnly") && l.contains("SameSite=Lax") && l.contains("Path=/") && l.ends_with("; Secure"), "{l}");
            assert!(!l.to_ascii_lowercase().contains("domain="), "{l}");
        }
        assert_eq!(lines(true, false).len(), 1, "window closed: the __Host- name alone");
        let http = lines(false, true);
        assert_eq!(http.len(), 1, "plain http: the plain name alone");
        assert!(http[0].starts_with("Set-Cookie: k2_skin_session=k2skn_t;") && !http[0].contains("Secure"), "{http:?}");
    }

    #[test]
    fn skin_session_cookie_is_lax_not_strict() {
        let v = skin_session_cookie_set_value("k2skn_tok", false, 3600);
        assert!(v.contains("k2_skin_session=k2skn_tok"));
        assert!(v.contains("HttpOnly"));
        assert!(v.contains("SameSite=Lax"));
        assert!(!v.contains("SameSite=Strict"));
        assert!(v.contains("Path=/"));
        assert!(v.contains("Max-Age=3600"));
        assert!(!v.contains("Secure"), "{v}");
        let https = skin_session_cookie_set_value("k2skn_tok", true, 3600);
        assert!(https.contains("Secure"), "{https}");
        let clear = skin_session_cookie_clear_lines(false);
        assert!(clear.contains("Max-Age=0"));
        assert!(clear.contains("k2_skin_session="));
    }

    #[test]
    fn bearer_then_query_precedence_matches_hook_call_site() {
        // The `/hook/complete` scoped arm prefers the Bearer header and
        // falls back to `?token=`. Assert that exact resolution order here
        // so the contract is pinned even though the dispatcher wires it.
        let head_with_bearer =
            "POST /hook/complete?token=QVAL HTTP/1.1\r\nAuthorization: Bearer BVAL\r\n\r\n";
        let head_no_bearer = "POST /hook/complete?token=QVAL HTTP/1.1\r\nHost: x\r\n\r\n";

        let resolve = |head: &str| -> Option<String> {
            extract_bearer(head)
                .map(str::to_string)
                .filter(|s| !s.is_empty())
                .or_else(|| extract_token("token=QVAL").map(str::to_string))
        };
        assert_eq!(resolve(head_with_bearer).as_deref(), Some("BVAL"), "Bearer wins");
        assert_eq!(
            resolve(head_no_bearer).as_deref(),
            Some("QVAL"),
            "falls back to ?token= when no Bearer",
        );
    }

    // ── project_param: project_path / project fallback ──────────────

    #[test]
    fn project_param_returns_project_path_when_set() {
        let mut params = std::collections::HashMap::new();
        params.insert("project_path".to_string(), "/tmp/work".to_string());
        assert_eq!(project_param(&params), Some("/tmp/work".to_string()));
    }

    #[test]
    fn project_param_falls_back_to_project_alias() {
        let mut params = std::collections::HashMap::new();
        params.insert("project".to_string(), "/tmp/alias".to_string());
        assert_eq!(project_param(&params), Some("/tmp/alias".to_string()));
    }

    #[test]
    fn project_param_prefers_project_path_over_alias() {
        // Both set → primary key wins.
        let mut params = std::collections::HashMap::new();
        params.insert("project_path".to_string(), "/tmp/primary".to_string());
        params.insert("project".to_string(), "/tmp/alias".to_string());
        assert_eq!(project_param(&params), Some("/tmp/primary".to_string()));
    }

    #[test]
    fn project_param_returns_none_when_neither_set() {
        let params = std::collections::HashMap::new();
        assert_eq!(project_param(&params), None);
    }

    #[test]
    fn project_param_skips_empty_string_value() {
        // An empty value must be treated as "unset" so the fallback
        // alias key gets a chance. If `project_path=` is empty but
        // `project=/tmp/x` is set, callers expect /tmp/x.
        let mut params = std::collections::HashMap::new();
        params.insert("project_path".to_string(), "".to_string());
        params.insert("project".to_string(), "/tmp/x".to_string());
        assert_eq!(project_param(&params), Some("/tmp/x".to_string()));
    }

    // ── parse_params: thin wrapper over core's query parser ─────────

    #[test]
    fn parse_params_extracts_keys_from_query_string() {
        let params = parse_params("/cli/foo", "name=bar&token=xyz");
        assert_eq!(params.get("name").map(String::as_str), Some("bar"));
        assert_eq!(params.get("token").map(String::as_str), Some("xyz"));
    }

    #[test]
    fn parse_params_empty_query_returns_empty_map() {
        let params = parse_params("/cli/foo", "");
        assert!(
            params.is_empty(),
            "expected empty params, got: {params:?}",
        );
    }

    // ── request_wants_close: keep-alive break-out gate ──────────────

    #[test]
    fn request_wants_close_returns_false_when_header_absent() {
        // HTTP/1.1 default is keep-alive — absence of `Connection`
        // means the loop should keep going.
        let headers = "GET /cli/foo HTTP/1.1\r\nHost: 127.0.0.1\r\n";
        assert!(!request_wants_close(headers));
    }

    #[test]
    fn request_wants_close_returns_true_for_explicit_close() {
        let headers = "GET / HTTP/1.1\r\nConnection: close\r\n";
        assert!(request_wants_close(headers));
    }

    #[test]
    fn request_wants_close_returns_false_for_keep_alive() {
        // HTTP/1.0 clients send this explicitly to opt in; HTTP/1.1
        // ones may send it redundantly. Either way: not close.
        let headers = "GET / HTTP/1.1\r\nConnection: keep-alive\r\n";
        assert!(!request_wants_close(headers));
    }

    #[test]
    fn request_wants_close_is_case_insensitive_on_field_name_and_value() {
        // RFC 9110 §5.6: field names + token values are case-insensitive.
        // We must not miss `CONNECTION: CLOSE` or `connection: Close`.
        assert!(request_wants_close("GET / HTTP/1.1\r\nCONNECTION: CLOSE\r\n"));
        assert!(request_wants_close("GET / HTTP/1.1\r\nconnection: Close\r\n"));
    }

    #[test]
    fn request_wants_close_handles_token_in_multi_value_header() {
        // `Connection` is a comma-separated token list. `close` may
        // appear alongside e.g. `Upgrade`. We must find it.
        assert!(request_wants_close(
            "GET / HTTP/1.1\r\nConnection: keep-alive, close\r\n"
        ));
        assert!(request_wants_close(
            "GET / HTTP/1.1\r\nConnection: Upgrade, close\r\n"
        ));
    }

    #[test]
    fn request_wants_close_ignores_unrelated_headers_containing_close() {
        // `X-Close-Reason: close` is NOT a Connection header. The
        // field-name match must gate against this.
        let headers =
            "GET / HTTP/1.1\r\nX-Close-Reason: close\r\nCookie: close=foo\r\n";
        assert!(!request_wants_close(headers));
    }

    #[test]
    fn request_wants_close_handles_no_value() {
        // `Connection:` with no value should not match.
        let headers = "GET / HTTP/1.1\r\nConnection:\r\n";
        assert!(!request_wants_close(headers));
    }

    // ── request_is_chunked: H5 chunked-desync guard ─────────────────

    #[test]
    fn request_is_chunked_false_when_header_absent() {
        let headers = "POST /cli/x HTTP/1.1\r\nContent-Length: 12\r\n\r\n";
        assert!(!request_is_chunked(headers));
    }

    #[test]
    fn request_is_chunked_true_for_bare_chunked() {
        let headers = "POST /cli/x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert!(request_is_chunked(headers));
    }

    #[test]
    fn request_is_chunked_is_case_insensitive() {
        assert!(request_is_chunked(
            "POST / HTTP/1.1\r\nTRANSFER-ENCODING: CHUNKED\r\n"
        ));
        assert!(request_is_chunked(
            "POST / HTTP/1.1\r\ntransfer-encoding: Chunked\r\n"
        ));
    }

    #[test]
    fn request_is_chunked_matches_token_in_multi_value_list() {
        // e.g. `gzip, chunked` — chunked is the final framing coding.
        assert!(request_is_chunked(
            "POST / HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n"
        ));
    }

    #[test]
    fn request_is_chunked_false_for_unrelated_te_value() {
        // A non-chunked transfer-coding (rare but legal) must not trip it.
        let headers = "POST / HTTP/1.1\r\nTransfer-Encoding: gzip\r\n";
        assert!(!request_is_chunked(headers));
    }

    #[test]
    fn request_is_chunked_ignores_content_length_only() {
        // The normal daemon-client shape must pass through untouched.
        let headers =
            "POST /cli/awareness/publish HTTP/1.1\r\nContent-Type: application/json\r\nContent-Length: 3\r\n\r\n{}";
        assert!(!request_is_chunked(headers));
    }

    // ── token_still_valid: the 5s WS re-auth heartbeat boolean ──────
    //
    // This is the single predicate every long-lived WS loop acts on each
    // tick (grid/session-events already; Part 1a adds bytes/subscribe/
    // awareness/events). A revoked connect-user MUST flip it false within
    // one tick so the socket tears down within ~5s.

    #[test]
    fn token_still_valid_accepts_owner_token() {
        // The owner (local daemon) token is never revoked, so an
        // owner-opened socket must always re-validate.
        assert!(token_still_valid("owner-secret", "owner-secret"));
    }

    #[test]
    fn token_still_valid_rejects_empty_token() {
        // An empty token never authorizes — must fail closed even when
        // the expected owner token is empty (degenerate boot state).
        assert!(!token_still_valid("", "owner-secret"));
        assert!(!token_still_valid("", ""));
    }

    #[test]
    fn token_still_valid_rejects_unknown_non_owner_token() {
        // A non-empty token that is neither the owner token nor a live
        // session must fail (no session map entry → `validate_session`
        // returns None). No temp HOME needed: an unknown token can't
        // match any session regardless of store state.
        assert!(!token_still_valid("not-a-real-session", "owner-secret"));
    }

    // Redirect `$HOME` to a fresh tempdir so the `connect-users.json` store +
    // session lifecycle are isolated from the real machine and other tests,
    // run `f`, then restore `$HOME`. Delegates to the crate-wide
    // `test_support::with_temp_home` so this serializes on the SAME lock as
    // every other HOME-swapping test in the crate (e.g. the tunnel-TLS cert
    // tests). `$HOME` is a process-global singleton; a module-local lock would
    // not prevent cross-module stomping.
    use crate::test_support::with_temp_home;

    #[test]
    fn token_still_valid_follows_session_lifecycle_create_then_revoke() {
        // The end-to-end predicate the heartbeat depends on: a freshly
        // minted connect-user session re-validates true; after the owner
        // revokes (disable / remove / role-change → `revoke_user_sessions`)
        // the SAME token flips false on the very next recheck — which is
        // what tears the live WS down within ~5s.
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("reauth_user", "password123")
                .expect("add_user");
            let session = k2_core::connect_users::create_session("reauth_user");

            // Sanity: a session token is not the owner token, yet still
            // authorizes through the session-map path.
            assert_ne!(session.as_str(), owner);
            assert!(
                token_still_valid(&session, owner),
                "fresh session must re-validate",
            );

            // Owner revokes every session for this user (the in-memory
            // map drop performed by disable/remove/role-change).
            k2_core::connect_users::revoke_user_sessions("reauth_user");

            assert!(
                !token_still_valid(&session, owner),
                "revoked session must fail the next recheck (tears the WS down)",
            );
            // Owner token is independent of any user — never revoked.
            assert!(
                token_still_valid(owner, owner),
                "owner token survives a user revoke",
            );
        });
    }

    // ── token_is_owner_or_admin: federation owner-or-admin gate ──────────
    //
    // The sync boolean gate the owner-gated `/cli/federation/*` routes use so
    // a REMOTE owner/admin connect-user (who holds only a session token, never
    // the on-box owner token) can drive cross-server federation over the
    // tunnel — while a Member session stays barred. Mirrors `token_is_owner`'s
    // shape but broadens to the `can_manage_users` (Owner|Admin) tier, exactly
    // like the async `require_owner_or_admin` used for host Restart. These
    // assertions fail LOUDLY. `set_role` revokes live sessions, so the role is
    // set BEFORE the session is minted (so the session carries the new role).

    #[test]
    fn token_is_owner_or_admin_accepts_owner_token() {
        // The on-box owner token always passes (it maps to Role::Owner).
        assert!(token_is_owner_or_admin("token=owner-secret", "owner-secret"));
    }

    #[test]
    fn token_is_owner_or_admin_accepts_admin_session() {
        // A live connect-user session whose stored role is Admin passes.
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("admin_user", "password123")
                .expect("add_user");
            k2_core::connect_users::set_role("admin_user", k2_core::connect_users::Role::Admin)
                .expect("set_role admin");
            let session = k2_core::connect_users::create_session("admin_user");
            assert_ne!(session.as_str(), owner);
            assert!(
                token_is_owner_or_admin(&format!("token={session}"), owner),
                "an Admin-role connect-user session must pass the owner-or-admin gate",
            );
        });
    }

    #[test]
    fn daemon_version_override_is_owner_token_or_owner_login_only() {
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            assert!(may_override_daemon_version(&format!("token={owner}"), owner), "the owner token");
            for (user, role) in [
                ("owner_login", Some(k2_core::connect_users::Role::Owner)),
                ("admin_login", Some(k2_core::connect_users::Role::Admin)),
                ("member_login", None),
            ] {
                k2_core::connect_users::add_user(user, "password123").expect("add_user");
                if let Some(r) = role {
                    k2_core::connect_users::set_role(user, r).expect("set_role");
                }
                let session = k2_core::connect_users::create_session(user);
                let got = may_override_daemon_version(&format!("token={session}"), owner);
                assert_eq!(got, user == "owner_login", "{user}: override allowed = {got}");
            }
            assert!(!may_override_daemon_version("token=", owner));
            assert!(!may_override_daemon_version("token=garbage", owner));
            assert!(!may_override_daemon_version("", owner));
        });
    }

    #[test]
    fn token_is_owner_or_admin_rejects_member_session() {
        // THE regression lock: a fully-valid Member session is rejected (Member
        // is the `add_user` default; can_manage_users is false for Member).
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("member_user", "password123")
                .expect("add_user");
            let session = k2_core::connect_users::create_session("member_user");
            assert_ne!(session.as_str(), owner);
            assert!(
                !token_is_owner_or_admin(&format!("token={session}"), owner),
                "a Member-role connect-user session must NOT pass the owner-or-admin gate",
            );
        });
    }

    // ── manage_refusal_body: 0.46.3 A3 ───────────────────────────────────
    //
    // An authenticated caller that can't manage hears "owner/admin only";
    // the unauthenticated body stays byte-identical (clients pin it).

    #[test]
    fn manage_refusal_unauthenticated_body_is_byte_identical() {
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            for q in ["", "token=", "token=not-a-session", "project=/tmp/x"] {
                assert_eq!(
                    manage_refusal_body(q, owner),
                    r#"{"error":"invalid or missing token"}"#,
                    "query {q:?} must keep the pinned body",
                );
            }
        });
    }

    #[test]
    fn manage_refusal_says_owner_admin_only_to_a_member_and_an_agent() {
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("member_user", "password123").expect("add_user");
            let session = k2_core::connect_users::create_session("member_user");
            assert_eq!(
                manage_refusal_body(&format!("token={session}"), owner),
                OWNER_ADMIN_ONLY_BODY,
                "a Member login is signed in: owner/admin only",
            );
            let sid = k2_core::session::SessionId::new();
            let passport = crate::session_token::mint_session_token(
                &sid,
                &sid.to_string(),
                crate::session_token::HookPrincipal {
                    workspace_uuid: "ws-manage-refusal".to_string(),
                    agent_address: "agent".to_string(),
                },
                crate::session_token::CredMode::ApiKey,
                crate::session_token::Provider::Anthropic,
            );
            assert_eq!(
                manage_refusal_body(&format!("token={passport}"), owner),
                OWNER_ADMIN_ONLY_BODY,
                "an agent passport is signed in: owner/admin only",
            );
            let v: serde_json::Value =
                serde_json::from_str(OWNER_ADMIN_ONLY_BODY).expect("owner/admin body is JSON");
            assert_eq!(v["error"], "owner/admin only");
            assert_eq!(v["code"], "owner_admin_only");
        });
    }

    #[test]
    fn token_is_owner_or_admin_rejects_unknown_and_empty() {
        // An unknown (non-owner, non-session) token and an empty/missing token
        // are all rejected — fail closed.
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            assert!(
                !token_is_owner_or_admin("token=not-a-session", owner),
                "unknown token must be rejected",
            );
            assert!(
                !token_is_owner_or_admin("token=", owner),
                "empty token value must be rejected",
            );
            assert!(
                !token_is_owner_or_admin("project=/tmp/x", owner),
                "missing token param must be rejected",
            );
        });
    }

    // ── authorize_send_message: Composer 1c capability gate (D4) ───────
    //
    // The load-bearing security gate for the send-message route. The owner
    // token is ALWAYS allowed; a connect-user login with role >= Member is
    // allowed whatever the per-agent "Let agents on other servers message
    // this agent" switch says (that switch is federation-only since
    // 2026-10-16); everything else is Denied (→ drain-then-403). These
    // assertions fail LOUDLY.

    /// Pin the switch OFF everywhere the gate could read it, so a test that
    /// expects "allowed" proves the switch is not consulted.
    fn pin_remote_switch_off() {
        k2_core::app_settings::update(serde_json::json!({ "allowRemoteInstruct": false }))
            .expect("master off");
        assert!(!k2_core::app_settings::load().allow_remote_instruct);
    }

    #[test]
    fn authorize_send_message_owner_always_allowed() {
        with_temp_home(|| {
            pin_remote_switch_off();
            let owner = "owner-token-xyz";
            assert_eq!(
                authorize_send_message(&format!("token={owner}"), owner),
                SendMessageAuth::Owner,
            );
        });
    }

    #[test]
    fn authorize_send_message_unknown_token_denied() {
        // A non-owner, non-session token is rejected.
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            assert_eq!(
                authorize_send_message("token=not-a-session", owner),
                SendMessageAuth::Denied,
            );
            // Missing token param → Denied.
            assert_eq!(authorize_send_message("project=/tmp/x", owner), SendMessageAuth::Denied);
        });
    }

    #[test]
    fn authorize_send_message_member_allowed_with_switch_off() {
        // People who log in can always message agents —
        // the switch is off, the Member login is still allowed, and `from`
        // is THEIR username (D3 — never the body).
        with_temp_home(|| {
            pin_remote_switch_off();
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("member_user", "password123").expect("add_user");
            assert_eq!(
                k2_core::connect_users::role_for_user("member_user"),
                Some(k2_core::connect_users::Role::Member),
            );
            let session = k2_core::connect_users::create_session("member_user");
            assert_eq!(
                authorize_send_message(&format!("token={session}"), owner),
                SendMessageAuth::ConnectUser { username: "member_user".to_string() },
            );
        });
    }

    #[test]
    fn authorize_send_message_admin_allowed_with_switch_off() {
        with_temp_home(|| {
            pin_remote_switch_off();
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("admin_user", "password123").expect("add_user");
            k2_core::connect_users::set_role("admin_user", k2_core::connect_users::Role::Admin)
                .expect("set_role admin");
            assert_eq!(
                k2_core::connect_users::role_for_user("admin_user"),
                Some(k2_core::connect_users::Role::Admin),
            );
            // set_role bumps the token epoch; mint the session after it.
            let session = k2_core::connect_users::create_session("admin_user");
            assert_eq!(
                authorize_send_message(&format!("token={session}"), owner),
                SendMessageAuth::ConnectUser { username: "admin_user".to_string() },
            );
        });
    }

    #[test]
    fn authorize_send_message_revoked_token_denied_at_gate() {
        // M2 (gate half): a revoked connect-user token flips to Denied on the
        // next request — no injection is authorized.
        with_temp_home(|| {
            pin_remote_switch_off();
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("member_user", "password123").expect("add_user");
            let session = k2_core::connect_users::create_session("member_user");

            // Sanity: allowed before revoke.
            assert_eq!(
                authorize_send_message(&format!("token={session}"), owner),
                SendMessageAuth::ConnectUser { username: "member_user".to_string() },
            );

            k2_core::connect_users::revoke_user_sessions("member_user");

            assert_eq!(
                authorize_send_message(&format!("token={session}"), owner),
                SendMessageAuth::Denied,
                "revoked session must be Denied (no injection authorized)",
            );
        });
    }

    #[test]
    fn authorize_send_message_disabled_user_denied() {
        // A login whose account was disabled is denied even with a token
        // minted while it was live.
        with_temp_home(|| {
            let owner = "owner-token-xyz";
            k2_core::connect_users::add_user("gone_user", "password123").expect("add_user");
            let session = k2_core::connect_users::create_session("gone_user");
            k2_core::connect_users::remove_user("gone_user").expect("remove_user");
            assert_eq!(
                authorize_send_message(&format!("token={session}"), owner),
                SendMessageAuth::Denied,
            );
        });
    }

    // ── v1_principal: the external /v1/* API-key auth gate (P3a) ────────
    //
    // Accepts the owner token (own-use) OR a valid non-revoked API key;
    // rejects garbage. The API-key path hits the shared in-memory test DB
    // (api_keys table) — no temp HOME needed (keys live in the DB, not a
    // $HOME file). These assertions fail LOUDLY.

    #[test]
    fn v1_principal_accepts_owner_token() {
        let owner = "owner-token-xyz";
        // Owner via ?token=.
        assert_eq!(
            v1_principal(&format!("token={owner}"), None, owner),
            Some(V1Principal::Owner),
        );
        // Owner via Bearer header (precedence: header wins over query).
        assert_eq!(
            v1_principal("token=garbage", Some(owner), owner),
            Some(V1Principal::Owner),
        );
        assert_eq!(v1_principal("token=owner-token-xyz", None, owner).unwrap().display_id(), "owner");
    }

    #[test]
    fn v1_principal_accepts_valid_api_key() {
        let owner = "owner-token-xyz";
        let (id, raw) =
            k2_core::api_keys::create_api_key(
                "v1-gate-test",
                Some("sk-ant-gate"),
                None,
                None,
                None,
                None,
            )
            .expect("mint key");

        // Via Bearer header (the preferred transport).
        let p = v1_principal("", Some(&raw), owner).expect("valid key authorizes");
        match &p {
            V1Principal::Api(ap) => {
                assert_eq!(ap.id, id);
                assert_eq!(ap.anthropic_key.as_deref(), Some("sk-ant-gate"));
                assert_eq!(ap.scope, "owner");
            }
            other => panic!("expected Api principal, got {other:?}"),
        }
        assert_eq!(p.display_id(), id, "display id is the api-key id, not 'owner'");

        // Via ?token= fallback (no Bearer).
        assert!(
            matches!(v1_principal(&format!("token={raw}"), None, owner), Some(V1Principal::Api(_))),
            "?token= API key authorizes when no Bearer",
        );
    }

    #[test]
    fn v1_principal_rejects_garbage_and_revoked() {
        let owner = "owner-token-xyz";
        // Garbage / missing → None (→ 401).
        assert_eq!(v1_principal("token=k2sk_not-real", None, owner), None);
        assert_eq!(v1_principal("", Some("k2sk_not-real"), owner), None);
        assert_eq!(v1_principal("", None, owner), None);
        assert_eq!(v1_principal("token=", Some(""), owner), None);

        // A revoked key no longer authorizes (immediate revocation).
        let (id, raw) =
            k2_core::api_keys::create_api_key("v1-revoke", None, None, None, None, None)
                .expect("mint");
        assert!(v1_principal("", Some(&raw), owner).is_some(), "valid before revoke");
        k2_core::api_keys::revoke_api_key(&id).expect("revoke");
        assert_eq!(
            v1_principal("", Some(&raw), owner),
            None,
            "revoked API key must be rejected at the v1 gate",
        );
    }

    #[test]
    fn api_principal_never_matches_owner_token() {
        // The owner token is NOT an API key — api_principal (the key-only
        // resolver) must return None for it (it only authorizes via the
        // combined v1_principal's owner arm).
        let owner = "owner-token-xyz";
        assert_eq!(api_principal(&format!("token={owner}"), None), None);
        assert_eq!(api_principal("", Some(owner)), None);
    }

    #[test]
    fn host_is_skin_front_door_matches_skin_dot_prefix() {
        assert!(host_is_skin_front_door(
            "GET /cli/thread HTTP/1.1\r\nHost: skin.rosita.k2.dev\r\n\r\n"
        ));
        assert!(host_is_skin_front_door(
            "GET /cli/thread HTTP/1.1\r\nHost: Skin.RosiTa.k2.dev:443\r\n\r\n"
        ));
        assert!(!host_is_skin_front_door(
            "GET /cli/thread HTTP/1.1\r\nHost: rosita.k2.dev\r\n\r\n"
        ));
        assert!(!host_is_skin_front_door(
            "GET /cli/thread HTTP/1.1\r\nHost: notskin.rosita.k2.dev\r\n\r\n"
        ));
        assert!(!host_is_skin_front_door(
            "GET /cli/thread HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ));
        assert!(
            !host_is_skin_front_door(
                "GET /cli/thread HTTP/1.1\r\nHost: agents.dharma.k2.dev\r\n\r\n"
            ),
            "nested label without a Caddy target is not the front door"
        );
    }

    // ── 0.47.0: no phone waits for Keep ─────────────────────────────────

    /// A phone paired from the owner token is never limited to its sign-in
    /// routes (0.46.20's Keep wait is gone): the gate lets every route
    /// through, like a password sign-in of the same login.
    #[test]
    fn a_phone_paired_from_the_owner_token_reaches_every_route() {
        with_temp_home(|| {
            k2_core::connect_users::add_user("lim_owner", "password123").expect("add");
            k2_core::connect_users::set_role("lim_owner", k2_core::connect_users::Role::Owner).expect("owner");
            let code = k2_core::connect_device_pairing::mint("lim_owner", "owner-token").expect("mint");
            let phone = k2_core::connect_device_pairing::redeem(&code.code, "lim-phone", "Phone").expect("store").expect("pairs").token;
            assert!(!k2_core::connect_users::device_session_needs_own_pairing(&phone), "no phone waits for Keep");
            let q = format!("token={phone}");
            for (path, post) in [
                ("/cli/users/set-password", true),
                ("/cli/users/set-role", true),
                ("/cli/users/set-disabled", true),
                ("/cli/users", false),
                ("/cli/vault/grant", true),
                ("/cli/voice/transcripts", false),
                ("/cli/auth/device/revoke", true),
                ("/cli/approve/rule", true),
                ("/cli/projects/list", false),
                ("/events", false),
                ("/cli/auth/whoami", false),
                ("/cli/auth/devices", false),
                ("/boot-status", false),
            ] {
                if let Some(r) = session_password_gate(path, &q, "owner-tok", post) {
                    panic!("{path} refused: {} {}", r.status, r.body);
                }
            }
            // A password sign-in of the same login was never limited.
            let plain = k2_core::connect_users::create_session("lim_owner");
            assert!(session_password_gate("/cli/users/set-password", &format!("token={plain}"), "owner-tok", true).is_none());
        });
    }

    // ── phone-web-off: the device-session wall exception ────────────────

    fn paired_device_token(user: &str) -> String {
        k2_core::connect_users::add_user(user, "password123").expect("add_user");
        let code = k2_core::connect_device_pairing::mint(user, "owner-token").expect("mint pairing code");
        k2_core::connect_device_pairing::redeem(&code.code, "ios-install", "Phone")
            .expect("session store")
            .expect("code pairs")
            .token
    }

    #[test]
    fn only_a_device_session_outside_a_cookie_passes_the_web_wall() {
        with_temp_home(|| {
            let device = paired_device_token("wall_phone");
            let plain = k2_core::connect_users::create_session("wall_phone");
            // Bearer folded into `token=` by effective_auth_query.
            assert!(device_session_passes_web_wall(&format!("token={device}"), false));
            assert!(
                !device_session_passes_web_wall(&format!("token={device}"), true),
                "a cookie-borne credential is the browser session the wall stops"
            );
            assert!(
                !device_session_passes_web_wall(&format!("token={plain}"), false),
                "a password login's session is not a device session"
            );
            assert!(!device_session_passes_web_wall("token=not-a-real-token", false));
            assert!(!device_session_passes_web_wall("token=", false));
            assert!(!device_session_passes_web_wall("", false));
            // Ended with the user's sessions (kick / password change).
            k2_core::connect_users::revoke_user_sessions("wall_phone");
            assert!(!device_session_passes_web_wall(&format!("token={device}"), false));
        });
    }

    #[test]
    fn the_redeem_route_allows_the_edge_but_not_a_browser_page() {
        let req = |extra: &str| format!("POST /cli/auth/device/pair HTTP/1.1\r\nHost: rosita.k2.dev\r\n{extra}\r\n");
        assert!(!pair_request_is_browser_shaped(&req("")), "native HTTP from the phone");
        assert!(!pair_request_is_browser_shaped(&req("X-K2-Client: web\r\nX-Forwarded-Host: rosita.app.k2.dev\r\n")), "the edge");
        assert!(!pair_request_is_browser_shaped(&req("Origin: tauri://localhost\r\nSec-Fetch-Site: cross-site\r\n")));
        assert!(pair_request_is_browser_shaped(&req("Origin: https://rosita.app.k2.dev\r\n")));
        assert!(pair_request_is_browser_shaped(&req("Origin: https://evil.example\r\nX-K2-Client: web\r\n")));
        assert!(pair_request_is_browser_shaped(&req("Sec-Fetch-Dest: empty\r\n")), "any Sec-Fetch-* without Origin");
        assert!(pair_request_is_browser_shaped(&req("Origin: tauri://localhost\r\nOrigin: null\r\n")));
    }

    #[test]
    fn the_ended_gate_only_looks_at_session_shaped_tokens() {
        with_temp_home(|| {
            let owner = "f".repeat(64);
            let device = paired_device_token("ended_phone");
            assert!(device_session_ended_gate(&format!("token={device}"), &owner).is_none(), "live");
            k2_core::connect_users::revoke_user_sessions("ended_phone");
            let r = device_session_ended_gate(&format!("token={device}"), &owner).expect("ended");
            assert_eq!(r.status, "403 Forbidden");
            assert!(r.body.contains("\"device_session_ended\""), "{}", r.body);
            assert!(device_session_ended_gate(&format!("token={owner}"), &owner).is_none(), "the owner token");
            assert!(device_session_ended_gate("token=garbage", &owner).is_none());
            assert!(device_session_ended_gate("", &owner).is_none());
        });
    }

    #[test]
    fn browser_shaped_requests_are_recognised_for_the_mint_route() {
        // Brand k2's hosts, spelled out (the edge is its app.k2.dev).
        if k2_core::brand::BRAND_ID != "k2" {
            return;
        }
        let req = |extra: &str| format!("POST /cli/auth/device/pair-code HTTP/1.1\r\nHost: rosita.k2.dev\r\n{extra}\r\n");
        // Not a browser: CLI / desktop / Companion native HTTP, Tauri webviews.
        assert!(!request_is_browser_shaped(&req("")));
        assert!(!request_is_browser_shaped(&req("Authorization: Bearer x\r\n")));
        for o in TAURI_ORIGINS {
            assert!(
                !request_is_browser_shaped(&req(&format!("Origin: {o}\r\nSec-Fetch-Site: cross-site\r\n"))),
                "{o}"
            );
        }
        // Browser-shaped.
        assert!(request_is_browser_shaped(&req("X-K2-Client: web\r\n")), "the edge's marker");
        assert!(request_is_browser_shaped(&req("X-K2-CSRF: web\r\n")));
        assert!(request_is_browser_shaped(&req("Cookie: k2_session=abc\r\n")));
        assert!(request_is_browser_shaped(&req("X-Forwarded-Host: rosita.app.k2.dev\r\n")));
        assert!(request_is_browser_shaped(&req("Origin: https://rosita.app.k2.dev\r\n")));
        assert!(request_is_browser_shaped(&req("Origin: https://evil.example\r\n")));
        assert!(request_is_browser_shaped(&req("Origin: null\r\n")));
        assert!(request_is_browser_shaped(&req("Origin: tauri://localhost\r\nOrigin: https://x\r\n")), "two Origins");
        assert!(request_is_browser_shaped(&req("Sec-Fetch-Site: same-origin\r\n")), "no Origin but Sec-Fetch");
        assert!(request_is_browser_shaped(&req("Sec-Fetch-Mode: cors\r\n")));
        assert!(request_is_browser_shaped(
            "POST /cli/auth/device/pair-code HTTP/1.1\r\nHost: rosita.app.k2.dev\r\n\r\n"
        ));
        // A body line never counts as a header.
        assert!(!request_is_browser_shaped(
            "POST /cli/auth/device/pair-code HTTP/1.1\r\nHost: rosita.k2.dev\r\n\r\nOrigin: https://evil.example\r\n"
        ));
    }
}
