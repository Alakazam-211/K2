//! The wire contract (PRD §4, §6b, §7.1): what this box sends, to whom,
//! and how each answer is read. Public on purpose: people can read exactly
//! what their box sends.
//!
//! 1. **Box token** (PF11–PF12): `POST <connect>/api/identity/assert` with
//!    the tunnel bearer and `X-K2-Subdomain` (push S0 auth: the label, or
//!    the box's primary name with the names switch on), body
//!    `{aud}`; answer `{token, expiresAt}`, a 5-minute ES256 JWT naming
//!    this box's label. The tunnel token itself never goes to akri.
//! 2. **Submission** (§7.1): `POST <intake>/v1/submissions` with
//!    `Authorization: K2-Box <jwt>`, `Idempotency-Key: <clientId>` and the
//!    JSON body from [`submission_body`]. Answers: `201 {id}`, `200 {id,
//!    duplicate: true}`, `400 {code}`, `401 {code}`, `403 box_blocked`,
//!    `413`, `429 {retryAfterSecs, scope}`, `503 intake_paused
//!    {retryAfterSecs}`. With a person's screenshot the body carries
//!    [`Screenshot`] as `screenshot` (prd-feedback-screenshot-v1 §6.1, at
//!    most [`MAX_BODY_WITH_SCREENSHOT`]) and the attempt waits up to
//!    [`SCREENSHOT_TIMEOUT`].
//! 3. **Health** ([`get_health`]): `GET <intake>/health`, no auth; answer
//!    `200 {db, intake: "open" | "paused", ok}`. Asked only while rows that
//!    failed for the service being unreachable wait and nothing else is
//!    queued.
//!
//! Redirects are never followed (an intake must not steer the box to
//! another host). Before the intake or the relay route exists, both answer
//! 404 or fail to resolve: that is [`Outcome::Retry`] with
//! `service_unreachable` / `relay_not_ready`, never a refusal, so nothing
//! written is lost.

use std::time::Duration;

use serde_json::{json, Value as J};

use super::diagnostics::Section;
use super::screenshot::Meta;
use super::store::Row;
use crate::brand::LOGIN_NAME;
use crate::login_name;

pub const SUBMISSIONS_PATH: &str = "/v1/submissions";
pub const ASSERT_PATH: &str = "/api/identity/assert";
/// The intake's authorization scheme for a box token: a wire name the
/// intake reads, not the product's (`Authorization: K2-Box <jwt>`).
pub const AUTH_SCHEME: &str = "K2-Box";
const TIMEOUT: Duration = Duration::from_secs(20);
/// One attempt with a screenshot (about 2.7 MB up; 22 s at 1 Mbit/s).
pub const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(90);
/// The whole submission with a screenshot: the intake's cap
/// (`MAX_BODY_WITH_SCREENSHOT`, §6.1).
pub const MAX_BODY_WITH_SCREENSHOT: usize = 3 * 1024 * 1024;
/// The one image type sent.
pub const SCREENSHOT_MIME: &str = "image/png";

/// Retryable-failure codes kept in `last_error` (`<code>: <detail>`).
pub const E_UNREACHABLE: &str = "service_unreachable";
pub const E_RELAY_NOT_READY: &str = "relay_not_ready";
pub const E_RELAY_REFUSED: &str = "relay_refused";
pub const E_RATE_LIMITED: &str = "rate_limited";
pub const E_PAUSED: &str = "intake_paused";
pub const E_TOKEN: &str = "token_rejected";
/// The intake's `401` code for a box token whose `jti` it already saw.
pub const E_REPLAYED: &str = "replayed";

/// The intake's health check: `GET <intake>/health`, no auth.
pub const HEALTH_PATH: &str = "/health";

/// What the health check said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// `200` with `intake: "open"`: submissions are taken.
    Open,
    /// `200` with `intake: "paused"`: up, but not taking submissions.
    Paused,
    /// No answer, another status, or a body that isn't the health answer.
    Down(String),
}

impl Health {
    pub fn label(&self) -> &'static str {
        match self {
            Health::Open => "open",
            Health::Paused => "paused",
            Health::Down(_) => "down",
        }
    }
}

/// Read a health answer. Pure.
pub fn classify_health(status: u16, body: &str) -> Health {
    if status != 200 {
        return Health::Down(format!("the feedback service health check answered {status}"));
    }
    let intake = serde_json::from_str::<J>(body)
        .ok()
        .and_then(|v| v.get("intake").and_then(J::as_str).map(str::to_string));
    match intake.as_deref() {
        Some("open") => Health::Open,
        Some("paused") => Health::Paused,
        Some(other) => Health::Down(format!("the feedback service health check said intake {other}")),
        None => Health::Down("the feedback service health check answered without an intake state".into()),
    }
}

/// Ask the intake at `endpoint` (the same base the submissions go to)
/// whether it takes submissions: `GET <endpoint>/health`, no auth, no
/// redirects.
pub fn get_health(endpoint: &str) -> Health {
    let url = format!("{}{HEALTH_PATH}", endpoint.trim_end_matches('/'));
    let http = match client() {
        Ok(c) => c,
        Err(e) => return Health::Down(e),
    };
    match http.get(&url).send() {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let text = resp.text().unwrap_or_default();
            classify_health(status, &text)
        }
        Err(e) => Health::Down(short_transport_error(&e)),
    }
}

/// A row's picture as it goes out: the stored bytes and the meta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub png: Vec<u8>,
    pub meta: Meta,
}

impl Screenshot {
    /// The `screenshot` object (§6.1): `mime`, `source`, `capture` (a window
    /// picture only), `width`, `height`, `sha256` (lowercase hex of the
    /// PNG) and `data` (the PNG, standard base64 with padding).
    pub fn wire_json(&self) -> J {
        use base64::Engine;
        let mut v = json!({
            "mime": SCREENSHOT_MIME,
            "source": self.meta.source,
            "width": self.meta.width,
            "height": self.meta.height,
            "sha256": self.meta.sha256,
            "data": base64::engine::general_purpose::STANDARD.encode(&self.png),
        });
        if let Some(c) = self.meta.capture.as_deref() {
            v["capture"] = json!(c);
        }
        v
    }
}

/// The submission's JSON body: the row's fields, its stored versions
/// (`meta_json`), only when the person consented the diagnostics exactly
/// as they were previewed, and only for a person's row the screenshot they
/// saw.
pub fn submission_body(row: &Row, shot: Option<&Screenshot>) -> J {
    let mut body = json!({
        "clientId": row.id,
        "category": row.category,
        "text": row.body,
        "senderKind": row.sender_kind,
        "client": row.client,
    });
    let obj = body.as_object_mut().expect("object");
    if let Some(e) = row.contact_email.as_deref().filter(|e| !e.is_empty()) {
        obj.insert("contactEmail".into(), json!(e));
    }
    if let Ok(J::Object(meta)) = serde_json::from_str::<J>(&row.meta_json) {
        for k in ["k2Version", "daemonVersion", "installKind", "os", "osVersion", "arch", "locale"] {
            if let Some(v) = meta.get(k).filter(|v| v.is_string()) {
                obj.insert(k.into(), v.clone());
            }
        }
    }
    if let Some(sections) = row
        .diagnostics_json
        .as_deref()
        .and_then(|d| serde_json::from_str::<Vec<Section>>(d).ok())
        .filter(|s| !s.is_empty())
    {
        let sections: Vec<J> = sections.iter().map(|s| json!({"id": s.id, "title": s.title, "text": s.text})).collect();
        obj.insert("diagnostics".into(), json!({ "sections": sections }));
    }
    // Agents can't attach one (v1); a belt behind the routes.
    if let Some(s) = shot.filter(|_| row.sender_kind == "person") {
        obj.insert("screenshot".into(), s.wire_json());
    }
    // "Still happening" (contract-feedback-replies-v1 §5): the earlier
    // ticket this one follows. The intake links it, or ignores it.
    if let Some(t) = row.follows.as_deref().filter(|t| super::replies::is_ticket_id(t)) {
        obj.insert("follows".into(), json!(t));
    }
    body
}

/// How one submission attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `201 {id}` or `200 {id, duplicate: true}`.
    Sent { remote_id: String, duplicate: bool },
    /// Try again later. `after_secs` is the intake's `retryAfterSecs`.
    /// `reauth`: the intake answered `401 replayed` (the token's one-use
    /// `jti` was already spent), so the drain mints a fresh token and sends
    /// the same submission again at once, one time. That is safe: the
    /// intake keeps one row per `(box label, clientId)` and answers a
    /// resend of a stored one `200 {id, duplicate: true}`.
    Retry { code: String, detail: String, after_secs: Option<u64>, reauth: bool },
    /// The intake understood and rejected it: never retried.
    Refused { code: String, detail: String },
}

fn json_code(body: &str) -> Option<String> {
    let v: J = serde_json::from_str(body).ok()?;
    v.get("code")
        .or_else(|| v.get("error"))
        .and_then(|c| c.as_str())
        .map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(64).collect())
}

pub(crate) fn retry_after(body: &str, header: Option<&str>) -> Option<u64> {
    let from_body = serde_json::from_str::<J>(body)
        .ok()
        .and_then(|v| v.get("retryAfterSecs").and_then(|n| n.as_u64()));
    from_body
        .or_else(|| header.and_then(|h| h.trim().parse::<u64>().ok()))
        .map(|s| s.min(7 * 86_400))
}

/// Read an intake answer (pure).
pub fn classify(status: u16, body: &str, retry_after_header: Option<&str>) -> Outcome {
    let code = json_code(body);
    match status {
        200 | 201 => {
            let v: Option<J> = serde_json::from_str(body).ok();
            let id = v.as_ref().and_then(|v| v.get("id")).and_then(|i| i.as_str()).filter(|s| !s.is_empty());
            match id {
                Some(id) => Outcome::Sent {
                    remote_id: id.chars().take(128).collect(),
                    duplicate: v.as_ref().and_then(|v| v.get("duplicate")).and_then(|d| d.as_bool()).unwrap_or(false),
                },
                // Not our intake (a captive portal, a placeholder page).
                None => Outcome::Retry {
                    code: E_UNREACHABLE.into(),
                    detail: format!("the feedback service answered {status} without an id"),
                    after_secs: None,
                    reauth: false,
                },
            }
        }
        401 => {
            let detail = code.unwrap_or_else(|| "bad_assertion".into());
            Outcome::Retry { code: E_TOKEN.into(), reauth: detail == E_REPLAYED, detail, after_secs: None }
        }
        429 => Outcome::Retry {
            code: E_RATE_LIMITED.into(),
            detail: serde_json::from_str::<J>(body)
                .ok()
                .and_then(|v| v.get("scope").and_then(|s| s.as_str()).map(|s| format!("scope {s}")))
                .unwrap_or_else(|| "too many submissions".into()),
            after_secs: retry_after(body, retry_after_header),
            reauth: false,
        },
        503 if code.as_deref() == Some("intake_paused") => Outcome::Retry {
            code: E_PAUSED.into(),
            detail: "Alakazam paused the feedback intake".into(),
            after_secs: retry_after(body, retry_after_header),
            reauth: false,
        },
        // Not deployed yet, or a proxy in front of nothing: keep it.
        404 | 405 | 502 | 503 | 504 => Outcome::Retry {
            code: E_UNREACHABLE.into(),
            detail: format!("the feedback service answered {status}"),
            after_secs: retry_after(body, retry_after_header),
            reauth: false,
        },
        400..=499 => Outcome::Refused {
            code: code.clone().unwrap_or_else(|| format!("http_{status}")),
            detail: match status {
                403 => "the feedback service refused this server".into(),
                413 => "the feedback was too large for the service".into(),
                _ => format!("the feedback service refused it ({status})"),
            },
        },
        _ => Outcome::Retry {
            code: E_UNREACHABLE.into(),
            detail: format!("the feedback service answered {status}"),
            after_secs: None,
            reauth: false,
        },
    }
}

fn client() -> Result<reqwest::blocking::Client, String> {
    client_with(TIMEOUT)
}

pub(crate) fn client_with(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .redirect(crate::control_hosts::refuse_redirects())
        .timeout(timeout)
        .build()
        .map_err(|e| format!("build http client: {e}"))
}

/// One submission attempt (with the row's picture, when it has one: the
/// longer [`SCREENSHOT_TIMEOUT`]).
pub fn post_submission(endpoint: &str, jwt: &str, row: &Row, shot: Option<&Screenshot>) -> Outcome {
    let url = format!("{}{SUBMISSIONS_PATH}", endpoint.trim_end_matches('/'));
    let http = match client_with(if shot.is_some() { SCREENSHOT_TIMEOUT } else { TIMEOUT }) {
        Ok(c) => c,
        Err(e) => return Outcome::Retry { code: E_UNREACHABLE.into(), detail: e, after_secs: None, reauth: false },
    };
    let body = submission_body(row, shot).to_string();
    match http
        .post(&url)
        .header("Authorization", format!("{AUTH_SCHEME} {jwt}"))
        .header("Idempotency-Key", row.id.as_str())
        .header("Content-Type", "application/json")
        .body(body)
        .send()
    {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let ra = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
            let text = resp.text().unwrap_or_default();
            classify(status, &text, ra.as_deref())
        }
        Err(e) => Outcome::Retry {
            code: E_UNREACHABLE.into(),
            detail: short_transport_error(&e),
            after_secs: None,
            reauth: false,
        },
    }
}

pub(crate) fn short_transport_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "the feedback service did not answer in time".into()
    } else if e.is_connect() {
        "can't connect to the feedback service".into()
    } else {
        "can't reach the feedback service".into()
    }
}

/// A box token from the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxToken {
    pub token: String,
    /// Milliseconds since the epoch.
    pub expires_at_ms: i64,
}

/// Why no box token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// The relay has no assert route yet (404/405/501).
    NotReady(String),
    /// The relay refused this box's tunnel token (401/403).
    Refused(String),
    /// 429, with the wait.
    RateLimited(Option<u64>),
    /// Transport failure or a 5xx.
    Unreachable(String),
}

impl TokenError {
    /// As a drain [`Outcome::Retry`].
    pub fn as_retry(&self) -> Outcome {
        let (code, detail, after) = match self {
            TokenError::NotReady(d) => (E_RELAY_NOT_READY, d.clone(), None),
            TokenError::Refused(d) => (E_RELAY_REFUSED, d.clone(), None),
            TokenError::RateLimited(a) => (E_RATE_LIMITED, concat!("the ", login_name!(), " relay asked to wait").to_string(), *a),
            TokenError::Unreachable(d) => (E_RELAY_NOT_READY, d.clone(), None),
        };
        Outcome::Retry { code: code.into(), detail, after_secs: after, reauth: false }
    }
}

/// Parse an `expiresAt` (seconds, milliseconds or RFC 3339), else the
/// JWT's own `exp`, else 4 minutes from `now`.
pub fn token_expiry(expires_at: Option<&J>, jwt: &str, now_ms: i64) -> i64 {
    let from_field = expires_at.and_then(|v| match v {
        J::Number(n) => n.as_i64().map(|n| if n > 100_000_000_000 { n } else { n * 1000 }),
        J::String(s) => chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis()),
        _ => None,
    });
    from_field
        .or_else(|| jwt_exp_ms(jwt))
        .unwrap_or(now_ms + 240_000)
}

fn jwt_exp_ms(jwt: &str) -> Option<i64> {
    use base64::Engine;
    let payload = jwt.split('.').nth(1)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let v: J = serde_json::from_slice(&raw).ok()?;
    v.get("exp")?.as_i64().map(|s| s * 1000)
}

/// Read a relay answer (pure).
pub fn classify_token(status: u16, body: &str, retry_after_header: Option<&str>, now_ms: i64) -> Result<BoxToken, TokenError> {
    match status {
        200 | 201 => {
            let v: J = serde_json::from_str(body).map_err(|_| TokenError::Unreachable("the relay answered without a token".into()))?;
            let token = v
                .get("token")
                .and_then(|t| t.as_str())
                .filter(|t| t.split('.').count() == 3)
                .ok_or_else(|| TokenError::Unreachable("the relay answered without a token".into()))?
                .to_string();
            let expires_at_ms = token_expiry(v.get("expiresAt"), &token, now_ms);
            Ok(BoxToken { token, expires_at_ms })
        }
        404 | 405 | 501 => Err(TokenError::NotReady(format!(
            "{LOGIN_NAME} can't vouch for this server yet (the relay answered {status})"
        ))),
        401 | 403 => Err(TokenError::Refused(
            json_code(body).unwrap_or_else(|| format!("the relay refused this server ({status})")),
        )),
        429 => Err(TokenError::RateLimited(retry_after(body, retry_after_header))),
        _ => Err(TokenError::Unreachable(format!("the {LOGIN_NAME} relay answered {status}"))),
    }
}

/// Multi-zone A7: [`fetch_token`] with `subdomain` and, when it was a full
/// name refused as [`crate::tunnel::names::ZONE_NOT_OWNED`] (its zone is no
/// longer this box's), ONCE more with the bare `label`, after asking for a
/// fresh names list. Never on `subdomain_not_owned`, never when the label
/// went out already, never twice.
pub fn with_zone_retry(
    subdomain: &str,
    label: &str,
    mut fetch: impl FnMut(&str) -> Result<BoxToken, TokenError>,
) -> Result<BoxToken, TokenError> {
    match fetch(subdomain) {
        Err(TokenError::Refused(code)) if code == crate::tunnel::names::ZONE_NOT_OWNED && subdomain != label => {
            crate::tunnel::names::zone_not_owned("identity assert");
            fetch(label)
        }
        other => other,
    }
}

/// `POST <connect>/api/identity/assert` with the tunnel bearer and
/// `subdomain` as `X-K2-Subdomain`.
///
/// `connect_bases` are tried in order
/// ([`crate::control_hosts::InOrder::send`]): the next base only when one
/// fails to connect. The token is the same whichever base hands it out.
pub fn fetch_token(
    connect_bases: &crate::control_hosts::InOrder,
    tunnel_token: &str,
    subdomain: &str,
    aud: &str,
    now_ms: i64,
) -> Result<BoxToken, TokenError> {
    let http = client().map_err(TokenError::Unreachable)?;
    match connect_bases.send(|base| {
        let url = format!("{}{ASSERT_PATH}", base.trim_end_matches('/'));
        http.post(&url)
            .header("Authorization", format!("Bearer {tunnel_token}"))
            .header("X-K2-Subdomain", subdomain)
            .header("Content-Type", "application/json")
            .body(json!({ "aud": aud }).to_string())
            .send()
    }) {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let ra = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
            let text = resp.text().unwrap_or_default();
            classify_token(status, &text, ra.as_deref(), now_ms)
        }
        Err(e) => Err(TokenError::Unreachable(if e.is_timeout() {
            concat!("the ", login_name!(), " relay did not answer in time").into()
        } else {
            concat!("can't reach the ", login_name!(), " relay").into()
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_feedback::store::State;

    fn row() -> Row {
        Row {
            id: "pf_0123456789012345678901".into(),
            created_at: 1,
            queued_at: 1,
            updated_at: 1,
            sender_kind: "agent".into(),
            sender: "agent:ws-secret-id".into(),
            client: "cli".into(),
            category: "bug".into(),
            body: "the tab froze".into(),
            contact_email: None,
            meta_json: r#"{"k2Version":"0.46.11","daemonVersion":"0.46.11","installKind":"app","os":"macos","osVersion":"26.1","arch":"aarch64","locale":"en-US","extra":"never"}"#.into(),
            state: State::Queued,
            attempts: 0,
            next_attempt_at: 1,
            last_error: None,
            remote_id: None,
            sent_at: None,
            diagnostics_json: None,
            screenshot_meta: None,
            follows: None,
        }
    }

    #[test]
    fn the_body_carries_exactly_the_contract_fields() {
        let b = submission_body(&row(), None);
        let keys: Vec<&String> = b.as_object().unwrap().keys().collect();
        let mut keys: Vec<&str> = keys.iter().map(|k| k.as_str()).collect();
        keys.sort();
        assert_eq!(
            keys,
            vec!["arch", "category", "client", "clientId", "daemonVersion", "installKind", "k2Version", "locale", "os", "osVersion", "senderKind", "text"]
        );
        assert!(!b.to_string().contains("ws-secret-id"), "the sender stays on the box: {b}");
        let mut r = row();
        r.contact_email = Some("a@b.co".into());
        r.diagnostics_json = Some(r#"[{"id":"versions","title":"Versions","text":"Daemon: 1"}]"#.into());
        let b = submission_body(&r, None);
        assert_eq!(b["contactEmail"], json!("a@b.co"));
        assert_eq!(b["diagnostics"], json!({"sections": [{"id": "versions", "title": "Versions", "text": "Daemon: 1"}]}));
    }

    /// "Still happening" (contract-feedback-replies-v1 §5): `follows` names
    /// the earlier ticket, only with a ticket id's shape; without one the
    /// body has no `follows` key at all.
    #[test]
    fn follows_goes_only_when_it_names_a_ticket() {
        assert!(submission_body(&row(), None).get("follows").is_none());
        let mut r = row();
        r.follows = Some("2b7c9a4e-0d1f-4c55-9a7e-3f1e2d3c4b5a".into());
        assert_eq!(submission_body(&r, None)["follows"], json!("2b7c9a4e-0d1f-4c55-9a7e-3f1e2d3c4b5a"));
        r.follows = Some("not a ticket; a b".into());
        assert!(submission_body(&r, None).get("follows").is_none(), "a bad shape is never sent");
    }

    fn shot(capture: Option<&str>) -> Screenshot {
        let png = crate::product_feedback::screenshot::fixture::png(5, 4);
        let sha256 = crate::product_feedback::screenshot::sha256_hex(&png);
        let meta = Meta { bytes: png.len(), width: 5, height: 4, source: (if capture.is_some() { "window" } else { "file" }).to_string(), capture: capture.map(str::to_string), sha256 };
        Screenshot { png, meta }
    }

    #[test]
    fn a_persons_screenshot_goes_as_base64_with_its_hash() {
        use base64::Engine;
        let mut r = row();
        r.sender_kind = "person".into();
        let s = shot(Some("page"));
        let b = submission_body(&r, Some(&s));
        let w = &b["screenshot"];
        let mut keys: Vec<&str> = w.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, vec!["capture", "data", "height", "mime", "sha256", "source", "width"]);
        assert_eq!((w["mime"].clone(), w["source"].clone(), w["capture"].clone()), (json!("image/png"), json!("window"), json!("page")));
        assert_eq!((w["width"].clone(), w["height"].clone()), (json!(5), json!(4)));
        let data = base64::engine::general_purpose::STANDARD.decode(w["data"].as_str().unwrap()).unwrap();
        assert_eq!(data, s.png, "the stored bytes, exactly");
        assert_eq!(w["sha256"], json!(crate::product_feedback::screenshot::sha256_hex(&data)));
        // A file has no capture.
        let f = submission_body(&r, Some(&shot(None)));
        assert!(f["screenshot"].get("capture").is_none(), "{f}");
        assert_eq!(f["screenshot"]["source"], json!("file"));
        // Never on an agent's row.
        let a = submission_body(&row(), Some(&s));
        assert!(a.get("screenshot").is_none(), "{a}");
        // The biggest picture fits the intake's cap.
        let max_b64 = (crate::product_feedback::screenshot::MAX_BYTES + 2) / 3 * 4;
        assert!(max_b64 + 64 * 1024 < MAX_BODY_WITH_SCREENSHOT);
    }

    #[test]
    fn intake_answers() {
        assert_eq!(classify(201, r#"{"id":"u1"}"#, None), Outcome::Sent { remote_id: "u1".into(), duplicate: false });
        assert_eq!(classify(200, r#"{"id":"u1","duplicate":true}"#, None), Outcome::Sent { remote_id: "u1".into(), duplicate: true });
        assert!(matches!(classify(200, "<html>portal</html>", None), Outcome::Retry { ref code, .. } if code == E_UNREACHABLE));
        assert!(matches!(classify(401, r#"{"code":"replayed"}"#, None), Outcome::Retry { reauth: true, ref detail, .. } if detail == "replayed"));
        // Any other 401 is no reason to send again at once.
        for b in [r#"{"code":"bad_assertion"}"#, r#"{"code":"assertion_expired"}"#, ""] {
            assert!(matches!(classify(401, b, None), Outcome::Retry { reauth: false, ref code, .. } if code == E_TOKEN), "{b}");
        }
        assert_eq!(
            classify(429, r#"{"retryAfterSecs":120,"scope":"box"}"#, None),
            Outcome::Retry { code: E_RATE_LIMITED.into(), detail: "scope box".into(), after_secs: Some(120), reauth: false }
        );
        assert!(matches!(classify(429, "", Some("30")), Outcome::Retry { after_secs: Some(30), .. }));
        assert!(matches!(classify(503, r#"{"code":"intake_paused","retryAfterSecs":600}"#, None), Outcome::Retry { ref code, after_secs: Some(600), .. } if code == E_PAUSED));
        for s in [404, 405, 502, 503, 504, 500] {
            assert!(matches!(classify(s, "nope", None), Outcome::Retry { ref code, .. } if code == E_UNREACHABLE), "{s}");
        }
        assert!(matches!(classify(400, r#"{"code":"bad_category"}"#, None), Outcome::Refused { ref code, .. } if code == "bad_category"));
        assert!(matches!(classify(403, r#"{"code":"box_blocked"}"#, None), Outcome::Refused { ref code, .. } if code == "box_blocked"));
        assert!(matches!(classify(413, "", None), Outcome::Refused { ref code, .. } if code == "http_413"));
    }

    #[test]
    fn health_answers() {
        assert_eq!(classify_health(200, r#"{"db":true,"intake":"open","ok":true}"#), Health::Open);
        assert_eq!(classify_health(200, r#"{"db":true,"intake":"paused","ok":true}"#), Health::Paused);
        for (s, b) in [
            (200, "<html>portal</html>"),
            (200, r#"{"ok":true}"#),
            (200, r#"{"intake":"closed"}"#),
            (404, "not found"),
            (502, r#"{"intake":"open"}"#),
            (503, r#"{"intake":"paused"}"#),
        ] {
            assert!(matches!(classify_health(s, b), Health::Down(ref d) if !d.is_empty()), "{s} {b}");
        }
        assert_eq!(Health::Open.label(), "open");
        assert_eq!(Health::Paused.label(), "paused");
        assert_eq!(Health::Down("x".into()).label(), "down");
    }

    #[test]
    fn health_is_asked_at_the_configured_intake_with_a_get_and_no_auth() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"db":true,"intake":"open","ok":true}"#;
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            req
        });
        assert_eq!(get_health(&format!("http://127.0.0.1:{port}/")), Health::Open);
        let req = seen.join().unwrap();
        assert!(req.starts_with("GET /health HTTP/1.1\r\n"), "{req}");
        assert!(!req.to_ascii_lowercase().contains("authorization:"), "no auth: {req}");
        // Nobody listening any more: down, with a reason.
        assert!(matches!(get_health(&format!("http://127.0.0.1:{port}")), Health::Down(ref d) if !d.is_empty()));
    }

    #[test]
    fn relay_answers() {
        let now = 1_000_000;
        let t = classify_token(200, r#"{"token":"a.b.c","expiresAt":1700000300}"#, None, now).unwrap();
        assert_eq!(t, BoxToken { token: "a.b.c".into(), expires_at_ms: 1_700_000_300_000 });
        let t = classify_token(200, r#"{"token":"a.b.c","expiresAt":"2026-11-10T00:05:00Z"}"#, None, now).unwrap();
        assert_eq!(t.expires_at_ms, chrono::DateTime::parse_from_rfc3339("2026-11-10T00:05:00Z").unwrap().timestamp_millis());
        assert_eq!(classify_token(200, r#"{"token":"a.b.c"}"#, None, now).unwrap().expires_at_ms, now + 240_000);
        assert!(matches!(classify_token(200, r#"{"token":"opaque"}"#, None, now), Err(TokenError::Unreachable(_))));
        assert!(matches!(classify_token(404, "", None, now), Err(TokenError::NotReady(_))));
        assert!(matches!(classify_token(401, r#"{"code":"bad_token"}"#, None, now), Err(TokenError::Refused(ref c)) if c == "bad_token"));
        assert_eq!(classify_token(429, r#"{"retryAfterSecs":60}"#, None, now), Err(TokenError::RateLimited(Some(60))));
        assert!(matches!(classify_token(502, "", None, now), Err(TokenError::Unreachable(_))));
    }

    #[test]
    fn jwt_exp_is_read_when_the_field_is_missing() {
        use base64::Engine;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"exp":1800000000}"#);
        let jwt = format!("eyJhbGciOiJFUzI1NiJ9.{payload}.sig");
        assert_eq!(token_expiry(None, &jwt, 0), 1_800_000_000_000);
    }

    /// Multi-zone A7: the identity assert retries a full name refused as
    /// `subdomain_zone_not_owned` once with the bare label and asks for a
    /// fresh names list. `subdomain_not_owned` is not retried, a refused
    /// label is not retried, and there is never a third call.
    #[test]
    fn the_assert_retries_a_zone_refusal_once_with_the_label() {
        use crate::tunnel::names::{zone_refresh_requests, ZONE_NOT_OWNED};
        let tok = || BoxToken { token: "a.b.c".into(), expires_at_ms: 1 };
        let refused = |code: &str| Err::<BoxToken, _>(TokenError::Refused(code.to_string()));
        let run = |sub: &str, answers: Vec<Result<BoxToken, TokenError>>| {
            let mut answers = answers.into_iter();
            let mut sent = Vec::new();
            let r = with_zone_retry(sub, "alice", |s| {
                sent.push(s.to_string());
                answers.next().expect("more calls than scripted answers")
            });
            (r, sent)
        };

        let before = zone_refresh_requests();
        let (r, sent) = run("alice.partner.example", vec![refused(ZONE_NOT_OWNED), Ok(tok())]);
        assert_eq!(r, Ok(tok()));
        assert_eq!(sent, vec!["alice.partner.example", "alice"]);
        assert_eq!(zone_refresh_requests(), before + 1, "a refresh is asked");

        let (r, sent) = run("alice.partner.example", vec![refused(ZONE_NOT_OWNED), refused(ZONE_NOT_OWNED)]);
        assert_eq!(r, refused(ZONE_NOT_OWNED));
        assert_eq!(sent.len(), 2, "never twice");
        assert_eq!(zone_refresh_requests(), before + 2);

        let (r, sent) = run("alice.partner.example", vec![refused("subdomain_not_owned")]);
        assert_eq!(r, refused("subdomain_not_owned"));
        assert_eq!(sent, vec!["alice.partner.example"], "subdomain_not_owned: no retry");

        let (r, sent) = run("alice", vec![refused(ZONE_NOT_OWNED)]);
        assert_eq!(r, refused(ZONE_NOT_OWNED));
        assert_eq!(sent, vec!["alice"], "the label already went out");
        assert_eq!(zone_refresh_requests(), before + 2, "no refresh for those");
    }

    /// A relay that answers by the X-K2-Subdomain it is sent: `full` gets
    /// `full_answer`, any other name `other_answer` (both `(status, body)`).
    /// Returns its base URL and the X-K2-Subdomain of every request read.
    fn relay(
        full: &'static str,
        full_answer: (u16, &'static str),
        other_answer: (u16, &'static str),
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let url = format!("http://127.0.0.1:{}", l.local_addr().expect("addr").port());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = seen.clone();
        std::thread::spawn(move || {
            for sock in l.incoming() {
                let Ok(mut sock) = sock else { continue };
                let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head = loop {
                    let Ok(n) = sock.read(&mut chunk) else { break String::new() };
                    if n == 0 {
                        break String::new();
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let t = String::from_utf8_lossy(&buf).to_string();
                    if let Some(end) = t.find("\r\n\r\n") {
                        let len: usize = t[..end]
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            break t[..end].to_string();
                        }
                    }
                };
                let sub = head
                    .lines()
                    .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("x-k2-subdomain")).map(|(_, v)| v.trim().to_string()))
                    .unwrap_or_default();
                let (status, body) = if sub == full { full_answer } else { other_answer };
                s2.lock().unwrap().push(sub);
                let _ = write!(sock, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (url, seen)
    }

    /// The zone retry over the k5 twin list (control hosts): the retry is
    /// outside the host list, so the bare label goes out at most ONCE in
    /// all, whichever host answers, and never after `subdomain_not_owned`.
    /// A refusal is an answer: the next host is never asked about it; only
    /// a failed connect moves on.
    #[test]
    fn the_zone_retry_sends_the_label_at_most_once_over_a_two_host_list() {
        use crate::control_hosts::InOrder;
        const FULL: &str = "alice.partner.example";
        const ZONE: (u16, &str) = (403, r#"{"error":"subdomain_zone_not_owned"}"#);
        const NOT_OWNED: (u16, &str) = (403, r#"{"error":"subdomain_not_owned"}"#);
        const OK: (u16, &str) = (200, r#"{"token":"a.b.c","expiresAt":1800000000000}"#);
        let assert_via = |list: &InOrder| with_zone_retry(FULL, "alice", |sub| fetch_token(list, "tok", sub, "aud", 0));
        let seen = |s: &std::sync::Arc<std::sync::Mutex<Vec<String>>>| s.lock().unwrap().clone();
        let closed = crate::test_env::ClosedPort::new();
        let dead = format!("http://127.0.0.1:{}", closed.port());

        // subdomain_not_owned from the first host: no retry, the second host never asked.
        let (a, a_seen) = relay(FULL, NOT_OWNED, OK);
        let (b, b_seen) = relay(FULL, OK, OK);
        let r = assert_via(&InOrder::new(vec![a, b]));
        assert_eq!(r, Err(TokenError::Refused("subdomain_not_owned".into())));
        assert_eq!(seen(&a_seen), vec![FULL]);
        assert!(seen(&b_seen).is_empty(), "a refusal is an answer: no next host");

        // A zone refusal from the first host, every time: one label resend, to that host only.
        let (a, a_seen) = relay(FULL, ZONE, ZONE);
        let (b, b_seen) = relay(FULL, OK, OK);
        let r = assert_via(&InOrder::new(vec![a, b]));
        assert_eq!(r, Err(TokenError::Refused(crate::tunnel::names::ZONE_NOT_OWNED.into())));
        assert_eq!(seen(&a_seen), vec![FULL, "alice"]);
        assert!(seen(&b_seen).is_empty());

        // The first host doesn't connect: the second answers both, and the label still goes out once.
        let (b, b_seen) = relay(FULL, ZONE, ZONE);
        let r = assert_via(&InOrder::new(vec![dead.clone(), b]));
        assert_eq!(r, Err(TokenError::Refused(crate::tunnel::names::ZONE_NOT_OWNED.into())));
        assert_eq!(seen(&b_seen), vec![FULL, "alice"], "at most one bare-label send in all");

        // And the label's answer is used when it is a token.
        let (b, b_seen) = relay(FULL, ZONE, OK);
        let r = assert_via(&InOrder::new(vec![dead, b])).expect("the label is vouched for");
        assert_eq!(r.token, "a.b.c");
        assert_eq!(seen(&b_seen), vec![FULL, "alice"]);
    }
}
