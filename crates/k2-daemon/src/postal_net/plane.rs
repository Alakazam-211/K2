//! The Postal plane over HTTPS (K2 Web's `/api/postal/v1`, plane contract
//! `docs/postal-plane-v1.md`): the transport postal-sdk's sans-IO
//! `plane` requests go through, the box's session, and the owner's
//! decide token.
//!
//! **Credentials, and who may use which:**
//! - **The box** (agent-grade): `POST /session` with the box's K2 Connect
//!   credential (`tunnel.token`, from the vault) answers a 1-hour `pst_`
//!   for the box's own Postal address (P-2). Every box call (`/me`, pairs,
//!   respond, reveal, hold, events) uses it; a 401 mints a new one once.
//!   The session names the address ([`PostalHost`]): its `label` (the
//!   Postal label, which may differ from the Connect label), a partner
//!   brand's `code` and the whole `host`; an older plane answers the label
//!   only, which is the plain `label.postal.bot`.
//! - **The owner** (people-grade): the `k2c_pd_` postal-decide token the
//!   owner approved for this label (the plane's device grant, P-7), kept in
//!   the vault and used only for `confirm` and `revoke`, and only after a
//!   person's answer. A `pst_` there is `owner_required`.
//!
//! Neither token, nor any body, is ever logged.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use k2_core::postal::sdk::plane::{self, Method, PlaneError, Request};

/// The plane's base URL (no path): `K2_POSTAL_PLANE_URL`, else K2 Web's
/// production host. The `/api/postal/v1` suffix is dropped if given.
pub fn base_url() -> String {
    let raw = std::env::var("K2_POSTAL_PLANE_URL").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let raw = raw.unwrap_or_else(|| k2_core::hosts::WEB_API_BASE.to_string());
    raw.trim_end_matches('/').trim_end_matches(plane::API).trim_end_matches('/').to_string()
}

/// What a plane call came back with.
pub type Answer = (u16, Vec<u8>);

/// HTTP for the plane. The daemon's is [`Https`]; tests bring their own.
pub trait Transport: Send + Sync {
    /// One v1 call with `bearer`. `Err` is a transport failure (no answer).
    fn call(&self, bearer: &str, req: &Request) -> Result<Answer, String>;
    /// An unversioned JSON POST with no bearer (the device grant).
    fn post_open(&self, path: &str, body: &serde_json::Value) -> Result<Answer, String>;
}

/// reqwest, blocking (the Postal loop is a plain thread). The client is
/// made, and every call sent, through [`super::off_async`]: a card's
/// answer or a route can reach the plane from inside the tokio runtime,
/// where this client must not run.
pub struct Https {
    /// The plane's base. Each call tries it, then (when it is the
    /// compiled-in one) its twin under our other zone
    /// (`hosts::WEB_API_FALLBACKS`, as `control_hosts::in_order` allows at
    /// that moment: [`bases_for`]), the next only when one didn't connect or
    /// answered a redirect (never followed). Worked out per call, never at
    /// start: a daemon running across k2.dev's trust end drops the k2.dev
    /// twin then, and a change of the fallback switch counts at once.
    base: String,
    client: reqwest::blocking::Client,
}

/// The bases one call to the plane at `base` tries, in order, now.
pub fn bases_for(base: &str) -> k2_core::control_hosts::InOrder {
    k2_core::control_hosts::in_order(base, k2_core::hosts::WEB_API_BASE, k2_core::hosts::WEB_API_FALLBACKS)
}

impl Https {
    pub fn new(base: String) -> Result<Self, String> {
        super::off_async(move || Self::build(base))
    }

    fn build(base: String) -> Result<Self, String> {
        let mut builder = reqwest::blocking::Client::builder()
            // Long enough for a 25 s events long poll.
            .timeout(Duration::from_secs(45))
            .connect_timeout(Duration::from_secs(10))
            .redirect(k2_core::control_hosts::refuse_redirects())
            .user_agent(concat!("k2-postal/", env!("CARGO_PKG_VERSION")));
        // Loopback (127.0.0.1, ::1, localhost) and plain http never use a
        // proxy; the plane's remote https host may use this box's proxy
        // settings (k2_core::proxy_rule). Each call is still sent once.
        if k2_core::proxy_rule::direct(&base) {
            builder = builder.no_proxy();
        }
        let client = builder.build().map_err(|e| format!("postal http client: {e}"))?;
        Ok(Self { base, client })
    }

    fn send(&self, bearer: &str, req: &Request) -> Result<Answer, String> {
        let send = |base: &str| {
            let url = format!("{base}{}", req.path);
            let rb = match req.method {
                Method::Get => self.client.get(&url),
                Method::Post => self.client.post(&url),
                Method::Put => self.client.put(&url),
            };
            let rb = rb.bearer_auth(bearer).header("Content-Type", "application/json");
            let rb = match &req.body {
                Some(b) => rb.body(b.clone()),
                None => rb,
            };
            rb.send()
        };
        // The path only, never the query or the body: a cursor or an id
        // is harmless, but keep the log line short and fixed.
        let path = req.path.split('?').next().unwrap_or("").to_string();
        let resp = bases_for(&self.base).send(send).map_err(|e| format!("postal plane {path}: {}", short(&e.to_string())))?;
        let status = resp.status().as_u16();
        let api = resp.headers().get("Postal-Api").and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = resp.bytes().map_err(|e| format!("postal plane {path}: {}", short(&e.to_string())))?.to_vec();
        if api.as_deref() != Some("1") {
            return Err(format!("postal plane {path}: answered {status} without Postal-Api: 1 (not a Postal plane v1)"));
        }
        Ok((status, body))
    }

    fn send_open(&self, path: &str, body: &serde_json::Value) -> Result<Answer, String> {
        let resp = bases_for(&self.base)
            .send(|base| self.client.post(format!("{base}{path}")).json(body).send())
            .map_err(|e| format!("postal plane {path}: {}", short(&e.to_string())))?;
        let status = resp.status().as_u16();
        let body = resp.bytes().map_err(|e| format!("postal plane {path}: {}", short(&e.to_string())))?.to_vec();
        Ok((status, body))
    }
}

impl Transport for Https {
    fn call(&self, bearer: &str, req: &Request) -> Result<Answer, String> {
        super::off_async(|| self.send(bearer, req))
    }

    fn post_open(&self, path: &str, body: &serde_json::Value) -> Result<Answer, String> {
        super::off_async(|| self.send_open(path, body))
    }
}

fn short(s: &str) -> String {
    s.chars().take(160).collect()
}

/// Why a call couldn't be made or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// No answer (DNS, TLS, timeout, not a Postal plane).
    Transport(String),
    /// A v1 error answer.
    Plane(PlaneError),
    /// This box has no K2 Connect credential (not paired with K2 Connect).
    NoConnect(String),
    /// The owner hasn't linked a decide token for this label yet.
    NoOwnerLink(String),
    /// The plane holds a decide token for this label that this server
    /// lost; only a person's ask replaces it (never an unattended one).
    LinkLost(String),
}

impl CallError {
    pub fn code(&self) -> String {
        match self {
            CallError::Transport(_) => "postal_unreachable".into(),
            CallError::Plane(e) => match e.code() {
                Some(plane::Code::Other(c)) => c.clone(),
                Some(c) => format!("{c:?}").chars().fold(String::new(), |mut s, ch| {
                    if ch.is_uppercase() && !s.is_empty() {
                        s.push('_');
                    }
                    s.push(ch.to_ascii_lowercase());
                    s
                }),
                None => "postal_plane_answer".into(),
            },
            CallError::NoConnect(_) => "postal_no_connect".into(),
            CallError::NoOwnerLink(_) => "postal_owner_link_missing".into(),
            CallError::LinkLost(_) => "postal_link_lost".into(),
        }
    }

    pub fn hint(&self) -> String {
        match self {
            CallError::Transport(e) => format!("the Postal network didn't answer: {e}"),
            CallError::Plane(e) => e.to_string(),
            CallError::NoConnect(e) => e.clone(),
            CallError::NoOwnerLink(label) => format!(
                "this server doesn't have its Postal approval token for {label} yet, so nobody here can accept friend requests: {}",
                super::decide_token::LINK_NOW
            ),
            CallError::LinkLost(label) => format!(
                "the Postal network holds an approval token for {label} that this server no longer has: {} (it replaces the old one)",
                super::decide_token::LINK_NOW
            ),
        }
    }

    /// Worth trying again later.
    pub fn is_retryable(&self) -> bool {
        match self {
            CallError::Transport(_) => true,
            CallError::Plane(e) => e.is_retryable(),
            CallError::NoConnect(_) | CallError::NoOwnerLink(_) | CallError::LinkLost(_) => false,
        }
    }
}

/// The box's Connect credential and label (`tunnel.json` + the vault).
pub fn connect_credential() -> Result<(String, String), CallError> {
    let cfg = k2_core::tunnel::config::load().map_err(|e| CallError::NoConnect(format!("this server's {} Connect settings can't be read: {e}", k2_core::product_name!())))?;
    let token = cfg.token.trim().to_string();
    let label = cfg.subdomain.trim().to_ascii_lowercase();
    if token.is_empty() || label.is_empty() {
        return Err(CallError::NoConnect(format!(
            "Postal uses this server's {p} Connect account, and this server isn't signed in to {p} Connect",
            p = k2_core::product_name!()
        )));
    }
    Ok((token, label))
}

/// Tests: the daemon's plane is made only for a stub on this machine
/// (`K2_POSTAL_PLANE_URL` on a loopback address). A test that reaches the
/// plane with none installed stops here, never with a client for the
/// production host; it takes `postal_net::test_kit::PostalKit`.
#[cfg(test)]
fn test_plane_on_this_machine() {
    let set = std::env::var("K2_POSTAL_PLANE_URL").ok();
    let loopback = set.as_deref().and_then(|u| url::Url::parse(u.trim()).ok()).is_some_and(|u| match u.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    });
    assert!(loopback, "no Postal plane installed for this test (K2_POSTAL_PLANE_URL is {set:?}, not a loopback address)");
}

/// What a decide-token mint came back with. No `Debug`: the token never
/// reaches a log line.
pub enum Mint {
    /// A new token for `label` (shown once: store it, never log it).
    Minted { token: String, label: String },
    /// The plane holds an active one already (`409 already_minted`).
    AlreadyMinted,
}

struct Session {
    token: String,
    host: PostalHost,
    until: Instant,
}

/// This box's Postal address host, as the plane's session names it:
/// `label.postal.bot`, or a partner brand's `label.code.postal.bot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostalHost {
    pub label: String,
    pub code: Option<String>,
}

impl PostalHost {
    /// `label` or `label.code`: what this box's handles are compared by,
    /// and the key its approval token is kept under (`postal.decide.<it>`,
    /// so a box with no code keeps the key it always had).
    pub fn name(&self) -> String {
        k2_core::postal::host_name_of(&self.label, self.code.as_deref())
    }

    /// `label.postal.bot` or `label.code.postal.bot`.
    pub fn host(&self) -> String {
        format!("{}.{}", self.name(), k2_core::postal::DOMAIN)
    }
}

/// The session's address fields (K2 Web's `/session` answer): `label`,
/// and since the brand namespace `code` (null: a plain address) and
/// `host` (the whole Postal host). An answer with only `label` is the
/// plain form. `host` and `label`/`code` that disagree are refused.
pub fn session_host(label: &str, code: Option<&str>, host: Option<&str>) -> Result<PostalHost, String> {
    let code = code.map(str::trim).filter(|c| !c.is_empty());
    let named = k2_core::postal::host_name_of(label.trim(), code).to_ascii_lowercase();
    let (l, c) = k2_core::postal::parse_host(&named).ok_or_else(|| format!("the session's address {named:?} isn't a Postal host"))?;
    if let Some(h) = host.map(str::trim).filter(|h| !h.is_empty()) {
        let whole = k2_core::postal::parse_host(h).ok_or_else(|| format!("the session's host {h:?} isn't a Postal host"))?;
        if whole != (l.clone(), c.clone()) {
            return Err(format!("the session's host {h:?} isn't its label and code ({named:?})"));
        }
    }
    Ok(PostalHost { label: l, code: c })
}

/// When the session's code isn't this build's brand code: what the
/// status says (the plane's answer is kept: the code comes from the
/// server's row there, and this build's brand file should match it).
pub fn code_mismatch(host: &PostalHost) -> Option<String> {
    let brand = k2_core::postal::brand_code();
    (host.code.as_deref() != brand).then(|| {
        format!(
            "This server's Postal address is {}, but this build's Postal code is {}: its brand file and its row on the Postal network disagree, so the owner asks {} support which one is right.",
            host.host(),
            brand.map(|c| format!("{c:?}")).unwrap_or_else(|| "none".into()),
            k2_core::product_name!()
        )
    })
}

/// One box's plane access.
pub struct Plane {
    pub transport: Box<dyn Transport>,
    /// Where the Connect credential comes from (tests give their own).
    pub credential: Box<dyn Fn() -> Result<(String, String), CallError> + Send + Sync>,
    session: Mutex<Option<Session>>,
    /// The last session's address, kept after the session ends: an
    /// approval token can still be found (and removed) with the plane down.
    known: Mutex<Option<PostalHost>>,
}

/// A session is used for 50 of its 60 minutes.
const SESSION_USE: Duration = Duration::from_secs(50 * 60);

impl Plane {
    pub fn new(transport: Box<dyn Transport>, credential: Box<dyn Fn() -> Result<(String, String), CallError> + Send + Sync>) -> Self {
        Self { transport, credential, session: Mutex::new(None), known: Mutex::new(None) }
    }

    /// The daemon's: HTTPS to [`base_url`], the Connect credential from
    /// this server's K2 Connect settings.
    pub fn daemon() -> Result<Self, String> {
        #[cfg(test)]
        test_plane_on_this_machine();
        Ok(Self::new(Box::new(Https::new(base_url())?), Box::new(connect_credential)))
    }

    fn mint(&self) -> Result<(String, PostalHost), CallError> {
        let (connect, _) = (self.credential)()?;
        let req = Request { method: Method::Post, path: format!("{}/session", plane::API), body: Some("{}".into()) };
        let (status, body) = self.transport.call(&connect, &req).map_err(CallError::Transport)?;
        #[derive(serde::Deserialize)]
        struct S {
            token: String,
            label: String,
            #[serde(default)]
            code: Option<String>,
            #[serde(default)]
            host: Option<String>,
        }
        let s: S = plane::parse(status, &body).map_err(CallError::Plane)?;
        if !s.token.starts_with("pst_") {
            return Err(CallError::Plane(PlaneError::BadBody("session token is not a pst_".into())));
        }
        let host = session_host(&s.label, s.code.as_deref(), s.host.as_deref()).map_err(|e| CallError::Plane(PlaneError::BadBody(e)))?;
        if let Some(why) = code_mismatch(&host) {
            k2_core::log_debug!("[postal] {why}");
        }
        *self.known.lock().unwrap_or_else(|p| p.into_inner()) = Some(host.clone());
        let mut g = self.session.lock().unwrap_or_else(|p| p.into_inner());
        *g = Some(Session { token: s.token.clone(), host: host.clone(), until: Instant::now() + SESSION_USE });
        Ok((s.token, host))
    }

    /// The live session (`pst_`, this box's Postal host), minted when
    /// there is none.
    pub fn session(&self) -> Result<(String, PostalHost), CallError> {
        {
            let g = self.session.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(s) = g.as_ref().filter(|s| s.until > Instant::now()) {
                return Ok((s.token.clone(), s.host.clone()));
            }
        }
        self.mint()
    }

    /// This box's Postal address host, from the session.
    pub fn host(&self) -> Result<PostalHost, CallError> {
        self.session().map(|(_, h)| h)
    }

    /// This box's whole Postal host name, `label` or `label.code` (see
    /// [`PostalHost::name`]), from the session: never the label alone.
    pub fn label(&self) -> Result<String, CallError> {
        self.host().map(|h| h.name())
    }

    /// The last session's address, if a session was ever made here (no
    /// plane call).
    pub fn known_host(&self) -> Option<PostalHost> {
        self.known.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn forget(&self) {
        *self.session.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// A box call; a 401 mints a fresh session and tries once more.
    pub fn box_call(&self, req: &Request) -> Result<Answer, CallError> {
        let (token, _) = self.session()?;
        let a = self.transport.call(&token, req).map_err(CallError::Transport)?;
        if a.0 != 401 {
            return Ok(a);
        }
        self.forget();
        let (token, _) = self.mint()?;
        self.transport.call(&token, req).map_err(CallError::Transport)
    }

    /// A box call parsed as `T`.
    pub fn box_json<T: for<'de> serde::Deserialize<'de>>(&self, req: &Request) -> Result<T, CallError> {
        let (s, b) = self.box_call(req)?;
        plane::parse(s, &b).map_err(CallError::Plane)
    }

    /// An owner call (confirm, revoke) with the decide token of `label`.
    pub fn owner_call(&self, label: &str, req: &Request) -> Result<Answer, CallError> {
        let token = k2_core::postal::keys::decide_token(label)
            .map_err(CallError::NoConnect)?
            .ok_or_else(|| CallError::NoOwnerLink(label.to_string()))?;
        self.transport.call(&token, req).map_err(CallError::Transport)
    }

    /// The Connect label this box's credential names (no plane call).
    pub fn connect_label(&self) -> Result<String, CallError> {
        (self.credential)().map(|(_, l)| l.trim().to_ascii_lowercase())
    }

    /// `POST /decide-token` with the box's Connect credential: the owner's
    /// `k2c_pd_` decide token for this box's Postal address (`me`, the
    /// session's). The plane mints one at a time: `409 already_minted`
    /// while one is active. The token is kept under `me`'s name; an answer
    /// that names another address is refused (an older plane's bare label
    /// for a box with a code is that box's).
    pub fn decide_token_mint(&self, me: &PostalHost) -> Result<Mint, CallError> {
        let (connect, connect_label) = (self.credential)()?;
        let req = Request { method: Method::Post, path: format!("{}/decide-token", plane::API), body: Some("{}".into()) };
        let (status, body) = self.transport.call(&connect, &req).map_err(CallError::Transport)?;
        #[derive(serde::Deserialize)]
        struct M {
            token: String,
            #[serde(default)]
            label: String,
            #[serde(default)]
            code: Option<String>,
            #[serde(default)]
            host: Option<String>,
        }
        let m: M = match plane::parse(status, &body) {
            Ok(m) => m,
            Err(e) => {
                let e = CallError::Plane(e);
                return if e.code() == "already_minted" { Ok(Mint::AlreadyMinted) } else { Err(e) };
            }
        };
        if !m.token.starts_with("k2c_pd_") {
            return Err(CallError::Plane(PlaneError::BadBody("decide token is not a k2c_pd_".into())));
        }
        let named = match (m.label.trim(), m.code.as_deref(), m.host.as_deref()) {
            ("", None, None) => me.clone(),
            // An older plane's answer: a label only (the Postal label, or
            // the Connect label it was before a Postal label of its own).
            (l, None, None) if l.eq_ignore_ascii_case(&me.label) || l.eq_ignore_ascii_case(connect_label.trim()) => me.clone(),
            (l, c, h) => session_host(if l.is_empty() { &me.label } else { l }, c, h).map_err(|e| CallError::Plane(PlaneError::BadBody(e)))?,
        };
        if named != *me {
            return Err(CallError::Plane(PlaneError::BadBody(format!(
                "the approval token is for {}, not this server's Postal address {}",
                named.host(),
                me.host()
            ))));
        }
        Ok(Mint::Minted { token: m.token, label: me.name() })
    }

    /// `POST /decide-token/revoke` with the box's Connect credential: how
    /// many tokens it revoked (none is fine: it is idempotent).
    pub fn decide_token_revoke(&self) -> Result<u64, CallError> {
        let (connect, _) = (self.credential)()?;
        let req = Request { method: Method::Post, path: format!("{}/decide-token/revoke", plane::API), body: Some("{}".into()) };
        let (status, body) = self.transport.call(&connect, &req).map_err(CallError::Transport)?;
        #[derive(serde::Deserialize)]
        struct R {
            revoked: u64,
        }
        plane::parse::<R>(status, &body).map(|r| r.revoked).map_err(CallError::Plane)
    }

    /// Start the owner's postal-decide device grant for `label` (RFC 8628):
    /// `(device_code, user_code, verification_uri_complete, interval)`.
    /// `me` is this box's Postal address: its label, and its whole host.
    pub fn owner_link_start(&self, me: &PostalHost) -> Result<(String, String, String, u64), CallError> {
        let body = serde_json::json!({ "client": "k2", "scope": "postal-decide", "label": me.label, "host": me.host() });
        let (s, b) = self
            .transport
            .post_open("/api/postal/cli/device", &body)
            .map_err(CallError::Transport)?;
        let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or(serde_json::Value::Null);
        if s != 200 {
            let code = v["error"].as_str().unwrap_or("device_grant_refused").to_string();
            return Err(CallError::Plane(PlaneError::Api { status: s, code: plane::Code::Other(code), message: String::new(), retry_after_s: None }));
        }
        let field = |k: &str| v[k].as_str().map(str::to_string);
        match (field("device_code"), field("user_code"), field("verification_uri_complete").or_else(|| field("verification_uri"))) {
            (Some(d), Some(u), Some(url)) => Ok((d, u, url, v["interval"].as_u64().unwrap_or(5).clamp(1, 60))),
            _ => Err(CallError::Plane(PlaneError::BadBody("device grant answer".into()))),
        }
    }

    /// One poll of the device grant: `Ok(Some(token))` once approved,
    /// `Ok(None)` while pending, `Err` when it ended (denied, expired).
    pub fn owner_link_poll(&self, device_code: &str) -> Result<Option<String>, String> {
        let (s, b) = self.transport.post_open(
            "/api/postal/cli/device/token",
            &serde_json::json!({ "device_code": device_code, "grant_type": "urn:ietf:params:oauth:grant-type:device_code" }),
        )?;
        let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or(serde_json::Value::Null);
        if s == 200 {
            return match (v["token"].as_str(), v["scope"].as_str()) {
                (Some(t), Some("postal-decide")) if t.starts_with("k2c_pd_") => Ok(Some(t.to_string())),
                _ => Err("the plane answered a token that isn't a postal-decide token".into()),
            };
        }
        match v["error"].as_str() {
            Some("authorization_pending") | Some("slow_down") => Ok(None),
            Some(e) => Err(e.to_string()),
            None => Err(format!("device grant poll answered {s}")),
        }
    }
}

#[cfg(test)]
mod bases_tests {
    use super::bases_for;

    /// The plane's bases follow the clock at each call: a k2.dev twin
    /// (brand k5's way back) is there before k2.dev's trust ends and gone
    /// from then on, for the same base; an override is alone.
    #[test]
    fn the_k2_dev_twin_goes_at_the_trust_end_without_a_restart() {
        let base = k2_core::hosts::WEB_API_BASE;
        let end = k2_core::hosts::K2_DEV_TRUST_ENDS_UNIX;
        let _sw = k2_core::test_env::EnvVar::set(k2_core::control_hosts::SWITCH_ENV, "0");
        let before = {
            let _now = k2_core::test_env::EnvVar::set(k2_core::hosts::NOW_ENV, (end - 1).to_string());
            bases_for(base).all().to_vec()
        };
        let after = {
            let _now = k2_core::test_env::EnvVar::set(k2_core::hosts::NOW_ENV, end.to_string());
            bases_for(base).all().to_vec()
        };
        assert_eq!(after, [base.to_string()], "no k2.dev twin from the trust end");
        if k2_core::brand::BRAND_ID == "k5" {
            assert_eq!(before, ["https://k5.dev".to_string(), "https://k2.dev".to_string()]);
        }
        assert_eq!(bases_for("http://127.0.0.1:9").all(), ["http://127.0.0.1:9"]);
    }
}
