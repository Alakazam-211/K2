//! K2 Connect **Pro multi-subdomain** routing map (PRD
//! `k2-connect-e2e-encryption.md` §7).
//!
//! A Pro user can register several nested subdomains under their personal
//! subdomain — `staging.<sub>.k2.dev`, `<git-sha>.<sub>.k2.dev`, … — each
//! pointing at a DIFFERENT internal endpoint on the same machine (e.g.
//! `localhost:3000`). Every nested host is routed by the relay's `*.<sub>.k2.dev`
//! wildcard to the user's ONE frpc tunnel, and the daemon's per-user wildcard
//! cert (E2E-1/E2E-3) already covers them — so creating a nested subdomain is
//! purely a *routing entry*: `<label> → target_endpoint`.
//!
//! ## What this module owns
//!
//! * [`SubdomainMap`] — the cached `label → target_endpoint` table plus the
//!   user's primary `subdomain` label, and the pure host-routing decision
//!   ([`SubdomainMap::route_for_host`]). O(1) per connection.
//! * A process-global [`arc_swap::ArcSwap`] cache the TLS listener reads on
//!   every connection ([`current`] / [`store`]), hot-swappable by the refresh
//!   loop with zero listener churn — same pattern as the cert hot-swap.
//! * [`fetch_map`] — the authenticated `GET <control-plane>/subdomains` call
//!   that the daemon's refresh loop uses to learn the account's subdomains
//!   over the SAME bearer-token channel the cert broker uses (the token in
//!   `~/.k2/tunnel.json`).
//!
//! ## How the daemon learns the map
//!
//! The control plane is the source of truth (Supabase-backed, §7). On the
//! lease cadence the daemon calls `GET /subdomains` with its tunnel bearer
//! token, parses `{ subdomains: [{label, target, ...}] }`, and stores the
//! result here. The TLS listener then routes inbound connections by Host.
//! Off by default: with E2E disabled the listener never even consults this.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};

use super::config::SUBDOMAIN_HOST;

/// Default K2 Connect control-plane base (the deployed contract). The
/// `/subdomains` API lives here. Overridable via [`CONTROL_PLANE_BASE_ENV`]
/// for staging / integration tests — mirrors the cert broker's
/// `K2_CERT_BROKER_URL` override.
pub const DEFAULT_CONTROL_PLANE_BASE: &str = crate::hosts::CONNECT_BASE;

/// Env var overriding [`DEFAULT_CONTROL_PLANE_BASE`].
pub const CONTROL_PLANE_BASE_ENV: &str = "K2_CONNECT_BASE";

/// HTTP timeout for a single `/subdomains` fetch. Short — a hung network
/// must never wedge the refresh loop past a tick; a missed refresh just
/// serves the previous (cached) map.
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// Resolve the control-plane base URL: [`CONTROL_PLANE_BASE_ENV`] if set
/// (non-blank), else [`DEFAULT_CONTROL_PLANE_BASE`]. A trailing slash is
/// trimmed so endpoint joins are clean.
pub fn control_plane_base() -> String {
    let base = match std::env::var(CONTROL_PLANE_BASE_ENV) {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => DEFAULT_CONTROL_PLANE_BASE.to_string(),
    };
    base.trim_end_matches('/').to_string()
}

/// The control-plane bases to try, in order ([`crate::control_hosts`]):
/// [`control_plane_base`] alone, as before, unless it is the compiled-in
/// base and the control-host fallback switch is on; then its k5 twin
/// follows it, tried only when it fails to connect.
pub fn control_plane_bases() -> crate::control_hosts::InOrder {
    crate::control_hosts::in_order(&control_plane_base(), DEFAULT_CONTROL_PLANE_BASE, crate::hosts::CONNECT_FALLBACKS)
}

/// Where an inbound TLS connection should be routed after the daemon
/// terminates TLS, decided purely from its Host/SNI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Route to the daemon itself (the existing behaviour: splice the
    /// decrypted stream to the local HTTP dispatcher). This is the primary
    /// `<sub>.k2.dev`, or any host we don't recognise as a *configured*
    /// nested label (fail-safe: never strand the primary tunnel).
    Daemon,
    /// Proxy the decrypted stream to this internal endpoint (e.g.
    /// `localhost:3000`) — a configured nested Pro subdomain.
    Internal(String),
    /// A nested label under the user's subdomain that has NO configured
    /// target. Reject cleanly (404 / clean close) rather than leaking to the
    /// daemon — an unprovisioned `<label>.<sub>.k2.dev` is not a daemon route.
    UnknownNested,
}

/// One subdomain row from the control plane's `GET /subdomains` response.
/// Routing still uses only `label`/`target`/`primary` ([`fetch_map`] drops
/// the rest). Plan checks for nested `k2 publish run` read `tier` from
/// the connected row — the live CLI does the same.
#[derive(Debug, Clone, Default, Deserialize)]
struct SubdomainRow {
    #[serde(default)]
    label: String,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    primary: bool,
    /// `"pro"` | `"single"` | `"free"` — present on the connected row.
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    connected: bool,
    #[serde(default)]
    current: bool,
    #[serde(default)]
    is_current: bool,
}

#[derive(Debug, Deserialize)]
struct SubdomainsResponse {
    #[serde(default)]
    subdomains: Vec<SubdomainRow>,
}

/// The cached routing table: the user's primary subdomain label plus the
/// `nested-label → internal target_endpoint` map. Cheap to clone (it's held
/// behind an `Arc`), looked up O(1) per connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubdomainMap {
    /// The user's primary subdomain label (e.g. `alice`). Hosts of the
    /// form `<sub>.k2.dev` route to the daemon. Empty when unknown (then we
    /// fail safe: only EXACT nested-label matches proxy; everything else →
    /// daemon).
    pub primary: String,
    /// `nested label → internal target endpoint`. Only NON-primary,
    /// targeted rows live here.
    pub targets: HashMap<String, String>,
}

impl SubdomainMap {
    /// Build a map from the primary label + the control-plane rows. The
    /// primary row (and any row without a target) is excluded from
    /// `targets`; the primary label is recorded separately.
    fn from_rows(primary: &str, rows: Vec<SubdomainRow>) -> Self {
        let primary = primary.trim().to_ascii_lowercase();
        let mut targets = HashMap::new();
        for row in rows {
            let label = row.label.trim().to_ascii_lowercase();
            if label.is_empty() || row.primary || label == primary {
                continue; // primary routes to the daemon, never proxied.
            }
            if let Some(t) = row.target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                targets.insert(label, t.to_string());
            }
        }
        Self { primary, targets }
    }

    /// Decide where a connection for `host` goes. `host` is the SNI/Host the
    /// daemon saw after TLS termination (case-insensitive; any `:port`
    /// suffix is ignored). Pure + O(1) — safe to call on the accept hot path.
    ///
    /// Rules (PRD §7):
    ///   * `<primary>.k2.dev`            → [`Route::Daemon`] (the primary tunnel)
    ///   * `<label>.<primary>.k2.dev`    → [`Route::Internal`] if `label` has a
    ///                                     configured target, else
    ///                                     [`Route::UnknownNested`]
    ///   * anything else (incl. an empty host, or a host outside this user's
    ///     subdomain space) → [`Route::Daemon`] (fail safe — never strand the
    ///     daemon's own traffic over a routing-map miss)
    /// The nested label a host names when it routes to a configured target
    /// (`jim` for `jim.<primary>.k2.dev`). `None` for the primary, unknown
    /// labels and hosts outside this account. Used by the App runtime's
    /// daemon-local route override (AR4): only a label the control plane
    /// already routes here can be overridden, so entitlement stays there.
    ///
    /// Multi-zone A4a: with the names switch on and a list held, the label
    /// under any of this box's names (`jim` for `jim.alice.partner.example`
    /// too); off, exactly as before ([`super::names::HostView::decide`]).
    pub fn nested_label(&self, host: &str) -> Option<String> {
        let view = super::names::host_view();
        view.decide("nested_label", host, || self.nested_label_built(host), |own| self.nested_label_among(host, own))
    }

    /// [`nested_label`](Self::nested_label) under the built name only
    /// (`<primary>.k2.dev`): today's rule, kept beside the new one.
    fn nested_label_built(&self, host: &str) -> Option<String> {
        if !matches!(self.route_for_host_built(host), Route::Internal(_)) {
            return None;
        }
        let host = host.trim().to_ascii_lowercase();
        let host = host.split(':').next().unwrap_or("").trim_end_matches('.').to_string();
        if self.primary.is_empty() {
            return Some(host);
        }
        let suffix = format!(".{}.{}", self.primary, SUBDOMAIN_HOST);
        host.strip_suffix(&suffix).map(str::to_string)
    }

    /// Is `host` under this box's subdomain (`<anything>.<primary>.k2.dev`)?
    /// Those names are K2's, and reach a site only through the E2E listener's
    /// gate, never through another door (`k2 publish` visibility, vs-live PA-4).
    /// Multi-zone A4a: with the names switch on and a list held, a name
    /// under any of this box's names.
    pub fn is_nested_name(&self, host: &str) -> bool {
        let view = super::names::host_view();
        view.decide("is_nested_name", host, || self.is_nested_name_built(host), |own| {
            let h = norm_host(host);
            own.iter().any(|n| super::names::label_under(&h, n).is_some())
        })
    }

    /// [`is_nested_name`](Self::is_nested_name) under the built name only:
    /// today's rule, kept beside the new one.
    fn is_nested_name_built(&self, host: &str) -> bool {
        if self.primary.is_empty() {
            return false;
        }
        let host = host.trim().to_ascii_lowercase();
        let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
        let suffix = format!(".{}.{SUBDOMAIN_HOST}", self.primary);
        host.strip_suffix(&suffix).is_some_and(|l| !l.is_empty())
    }

    /// Multi-zone A4a: with the names switch on and a list held, the same
    /// rules over every name in the list (each name to the daemon, a label
    /// under any of them to its target); off, exactly as before.
    pub fn route_for_host(&self, host: &str) -> Route {
        let view = super::names::host_view();
        view.decide("route_for_host", host, || self.route_for_host_built(host), |own| self.route_among(host, own))
    }

    /// [`route_for_host`](Self::route_for_host) over this box's names
    /// `own` (the list's, primary first).
    fn route_among(&self, host: &str, own: &[String]) -> Route {
        let host = norm_host(host);
        if host.is_empty() || own.iter().any(|n| *n == host) {
            return Route::Daemon;
        }
        match own.iter().find_map(|n| super::names::label_under(&host, n)) {
            Some(label) => match self.targets.get(label) {
                Some(t) => Route::Internal(t.clone()),
                None => Route::UnknownNested,
            },
            // Not under one of this box's names: the TLS door closes such a
            // name before routing; fail safe to the daemon, as before.
            None => Route::Daemon,
        }
    }

    /// [`nested_label`](Self::nested_label) over this box's names `own`.
    fn nested_label_among(&self, host: &str, own: &[String]) -> Option<String> {
        if !matches!(self.route_among(host, own), Route::Internal(_)) {
            return None;
        }
        let host = norm_host(host);
        own.iter().find_map(|n| super::names::label_under(&host, n)).map(str::to_string)
    }

    /// [`route_for_host`](Self::route_for_host) under the built name only
    /// (`<primary>.k2.dev`): today's rule, kept beside the new one.
    fn route_for_host_built(&self, host: &str) -> Route {
        let host = host.trim().to_ascii_lowercase();
        // Drop any port suffix (`host:443`).
        let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
        if host.is_empty() {
            return Route::Daemon;
        }

        // `<primary>.k2.dev` is the primary tunnel → daemon.
        if self.primary.is_empty() {
            // No known primary: only an EXACT configured nested target can
            // match (defensive — without a primary we can't classify nesting),
            // otherwise daemon.
            return self
                .targets
                .get(host)
                .map(|t| Route::Internal(t.clone()))
                .unwrap_or(Route::Daemon);
        }

        let primary_host = format!("{}.{}", self.primary, SUBDOMAIN_HOST);
        if host == primary_host {
            return Route::Daemon;
        }

        // Nested form: `<label>.<primary>.k2.dev`. Strip the
        // `.<primary>.k2.dev` suffix to get the label.
        let nested_suffix = format!(".{primary_host}");
        if let Some(label) = host.strip_suffix(&nested_suffix) {
            // A multi-segment label (`a.b.<primary>.k2.dev`) still resolves by
            // its full leading segment string; we look that whole thing up.
            if label.is_empty() {
                return Route::Daemon;
            }
            return match self.targets.get(label) {
                Some(t) => Route::Internal(t.clone()),
                None => Route::UnknownNested,
            };
        }

        // Outside this user's subdomain space (shouldn't happen given the
        // relay only routes `*.<sub>.k2.dev` here, but fail safe to daemon).
        Route::Daemon
    }
}

/// A host as the routing rules compare it: trimmed, lowercase, no port,
/// no trailing dot.
fn norm_host(host: &str) -> String {
    let host = host.trim().to_ascii_lowercase();
    host.split(':').next().unwrap_or("").trim_end_matches('.').to_string()
}

// ── Process-global cache (hot-swappable, like the cert ServerConfig) ──────

fn cache() -> &'static ArcSwap<SubdomainMap> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<ArcSwap<SubdomainMap>> = OnceLock::new();
    CACHE.get_or_init(|| ArcSwap::from_pointee(SubdomainMap::default()))
}

/// The current cached routing map (cheap `Arc` clone). The TLS listener calls
/// this once per connection. Defaults to an empty map (everything → daemon)
/// until the first successful refresh — so before the daemon has learned the
/// account's subdomains, behaviour is exactly today's (daemon-only).
pub fn current() -> Arc<SubdomainMap> {
    cache().load_full()
}

/// Hot-swap the cached map. Called by the refresh loop after a successful
/// fetch; a concurrent [`current`] reader keeps serving the old map until the
/// store lands, so there's no listener churn.
///
/// **Change broadcast (URLs & Ports drawer):** when the landed map DIFFERS
/// from the previously-cached one, fire
/// [`HookEvent::TunnelSubdomainsChanged`](crate::agent_hooks::HookEvent) so
/// the daemon can mirror a `tunnel_subdomains_changed` frame onto its
/// session-events bus. Doing the compare HERE (the single store chokepoint)
/// means every caller — the connector's refresh loop today, anything else
/// tomorrow — gets change detection for free, and an UNCHANGED refresh tick
/// (the steady state, every lease interval) emits nothing.
///
/// Returns whether the landed map differed from the previous cache (i.e.
/// whether the broadcast fired) — the on-demand refresh route reports this
/// to its caller. Statement-position callers may ignore it.
pub fn store(map: SubdomainMap) -> bool {
    let changed = swap_and_changed(map);
    if changed {
        crate::agent_hooks::emit(
            crate::agent_hooks::HookEvent::TunnelSubdomainsChanged,
            serde_json::Value::Null,
        );
    }
    changed
}

/// Swap the cache to `map`; report whether the newly-stored map differs
/// from what was cached before. Split from [`store`] so the compare logic
/// is testable without touching the process-global hook sink.
fn swap_and_changed(map: SubdomainMap) -> bool {
    let changed = **cache().load() != map;
    cache().store(Arc::new(map));
    changed
}

// ── Control-plane fetch (the daemon's "learn the map" call) ───────────────

fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .redirect(crate::control_hosts::refuse_redirects())
        .build()
        .map_err(|e| format!("http client build failed: {e}"))
}

fn bearer(token: &str) -> Result<String, String> {
    let t = token.trim();
    if t.is_empty() {
        return Err("no tunnel bearer token (cannot fetch subdomains)".to_string());
    }
    Ok(format!("Bearer {t}"))
}

/// GET `/subdomains` (same Bearer as [`fetch_map`]). Shared by the routing
/// map fetch and the Pro-plan check so we don't double-dial.
fn get_subdomains(token: &str) -> Result<SubdomainsResponse, String> {
    let auth = bearer(token)?;
    let client = http_client()?;
    let mut url = String::new();
    let resp = control_plane_bases()
        .send(|base| {
            url = format!("{base}/subdomains");
            client.get(&url).header("Authorization", auth.as_str()).send()
        })
        .map_err(|e| format!("GET {url}: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .map_err(|e| format!("read /subdomains response: {e}"))?;
    if !status.is_success() {
        return Err(map_cp_error(status.as_u16(), &text));
    }
    serde_json::from_str(&text)
        .map_err(|e| format!("parse /subdomains response: {e} (body: {})", truncate(&text, 200)))
}

/// Plan tier of the connected row (token match), else the row whose
/// label equals `primary`. Live CLI reads the same per-row `tier`.
fn tier_of_connected(rows: &[SubdomainRow], primary: &str) -> Option<String> {
    let primary = primary.trim().to_ascii_lowercase();
    let connected = rows.iter().find(|r| r.connected || r.current || r.is_current);
    let row = connected.or_else(|| {
        if primary.is_empty() {
            None
        } else {
            rows.iter()
                .find(|r| r.label.trim().eq_ignore_ascii_case(&primary))
        }
    })?;
    let t = row.tier.as_deref().unwrap_or("").trim().to_ascii_lowercase();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

/// The label the control plane confirms for THIS token, lowercased (relay
/// name binding, 0.46.8; [`super::confirmed_label`]): the one row with
/// `primary: true`, which k2-connect sets on "the parent subdomain the
/// token belongs to" (`GET /subdomains` resolves the row from the token,
/// `project_rows`). A row marked `connected` / `current` / `is_current`
/// also counts when no row is primary. Two primaries, or none of these, is
/// no confirmation: never a guess from the requested label or row order.
fn confirmed_of(rows: &[SubdomainRow]) -> Option<String> {
    let mut primaries = rows.iter().filter(|r| r.primary);
    let row = match (primaries.next(), primaries.next()) {
        (Some(r), None) => Some(r),
        (Some(_), Some(_)) => None,
        (None, _) => rows.iter().find(|r| r.connected || r.current || r.is_current),
    };
    row.map(|r| r.label.trim().to_ascii_lowercase()).filter(|l| !l.is_empty())
}

/// `GET /subdomains` → the token's confirmed label (`None` when no row is
/// marked as the token's). Records it ([`super::confirmed_label::remember`]).
pub fn fetch_confirmed_label(token: &str) -> Result<Option<String>, String> {
    crate::airgap::refuse()?;
    let parsed = get_subdomains(token)?;
    let l = confirmed_of(&parsed.subdomains);
    if let Some(l) = &l {
        super::confirmed_label::remember(token, l);
    }
    Ok(l)
}

/// Routing map + the connected row's plan tier. Nested `k2 publish run`
/// uses `tier == "pro"` as the Pro gate. [`fetch_map`] still returns only
/// the routing table (drops `tier`) so existing callers stay unchanged.
#[derive(Debug, Clone)]
pub struct AccountSubdomains {
    pub map: SubdomainMap,
    /// `"pro"` | `"single"` | `"free"` when the control plane sent it.
    pub tier: Option<String>,
}

/// Fetch the account's subdomains from the control plane and return the
/// routing map. `primary` is the user's primary subdomain label (from the
/// tunnel config) used to classify the primary vs. nested rows; `token` is
/// the tunnel bearer token (same one the cert broker sends).
///
/// Fail-loud on transport/HTTP/parse errors so the caller can log + retry on
/// the next tick (it keeps serving the cached map meanwhile — never silently
/// drops nested routing).
pub fn fetch_map(primary: &str, token: &str) -> Result<SubdomainMap, String> {
    Ok(fetch_account(primary, token)?.map)
}

/// GET `/subdomains` and return the routing map PLUS the connected row's
/// `tier`. `--no-tunnel` must never call this (no GET, no POST).
pub fn fetch_account(primary: &str, token: &str) -> Result<AccountSubdomains, String> {
    crate::airgap::refuse()?;
    let parsed = get_subdomains(token)?;
    let tier = tier_of_connected(&parsed.subdomains, primary);
    // Every live answer refreshes the cached tier (the refresh rule above
    // [`TIER_FRESH`]).
    note_tier(primary, tier.clone());
    // Every fetch renews the confirmed label (0.46.8 relay name binding).
    if let Some(l) = confirmed_of(&parsed.subdomains) {
        super::confirmed_label::remember(token, &l);
    }
    Ok(AccountSubdomains {
        map: SubdomainMap::from_rows(primary, parsed.subdomains),
        tier,
    })
}

/// Map control-plane `{ "error": "…" }` codes the CLI already dresses
/// (`pro_required` / `bad_label` / `label_taken` / `primary_undeletable`).
pub fn map_cp_error(status: u16, body: &str) -> String {
    let err = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.as_str())
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("detail")
                .and_then(|e| e.as_str())
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty());
    match err.as_str() {
        "pro_required" => {
            format!("pro_required: nested subdomains need a Pro plan{}", crate::hosts::dashboard_link(" (", ")"))
        }
        "bad_label" => {
            "bad_label: Invalid label (use lowercase letters, digits, and dashes).".into()
        }
        "label_taken" => "label_taken: That label is already taken.".into(),
        "primary_undeletable" | "label_is_primary" => {
            "primary_undeletable: Your primary subdomain cannot be removed.".into()
        }
        "" => format!(
            "/subdomains rejected (HTTP {status}): {}",
            truncate(body, 200)
        ),
        other => {
            if let Some(d) = detail {
                format!("{other}: {d}")
            } else {
                format!("/subdomains rejected (HTTP {status}): {other}")
            }
        }
    }
}

fn send_write(
    method: &str,
    path: &str,
    token: &str,
    json_body: Option<&str>,
) -> Result<String, String> {
    let auth = bearer(token)?;
    let method_of = match method {
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        "DELETE" => reqwest::Method::DELETE,
        other => return Err(format!("unsupported method {other}")),
    };
    let client = http_client()?;
    let mut url = String::new();
    let resp = control_plane_bases()
        .send(|base| {
            url = format!("{base}{path}");
            let mut req = client.request(method_of.clone(), &url).header("Authorization", auth.as_str());
            if let Some(body) = json_body {
                req = req
                    .header("Content-Type", "application/json")
                    .body(body.to_string());
            }
            req.send()
        })
        .map_err(|e| format!("{method} {url}: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .map_err(|e| format!("read {path} response: {e}"))?;
    if !status.is_success() {
        return Err(map_cp_error(status.as_u16(), &text));
    }
    Ok(text)
}

/// POST `/subdomains` `{ label, target }` — create a nested hostname.
pub fn create_subdomain(token: &str, label: &str, target: &str) -> Result<(), String> {
    let body = serde_json::json!({ "label": label, "target": target }).to_string();
    send_write("POST", "/subdomains", token, Some(&body)).map(|_| ())?;
    label_event(LabelEvent::Created(label));
    Ok(())
}

/// PUT `/subdomains/<label>` `{ target }` — repoint an existing hostname.
pub fn point_subdomain(token: &str, label: &str, target: &str) -> Result<(), String> {
    let path = format!(
        "/subdomains/{}",
        urlencoding_label(label)
    );
    let body = serde_json::json!({ "target": target }).to_string();
    send_write("PUT", &path, token, Some(&body)).map(|_| ())
}

/// DELETE `/subdomains/<label>` — drop the nested hostname. Does not
/// kill a published process (`k2 publish subdomain rm` stays hostname-only).
pub fn delete_subdomain(token: &str, label: &str) -> Result<(), String> {
    let path = format!(
        "/subdomains/{}",
        urlencoding_label(label)
    );
    send_write("DELETE", &path, token, None).map(|_| ())?;
    label_event(LabelEvent::Deleted(label));
    Ok(())
}

fn urlencoding_label(label: &str) -> String {
    let mut out = String::new();
    for b in label.trim().as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                out.push(*b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Serializes concurrent [`refresh_once`] callers — the connector's periodic
/// loop and the on-demand `/cli/tunnel/subdomains/refresh` route (plus the
/// claim/unclaim nudges) may overlap; back-to-back identical fetches are
/// harmless but pointless, and serializing keeps store ordering sane.
fn refresh_lock() -> &'static std::sync::Mutex<()> {
    use std::sync::{Mutex, OnceLock};
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Refresh the global cache once from the control plane. Returns
/// `(nested_targets_cached, changed)` on success — `changed` is whether the
/// landed map differed from the previous cache (i.e. whether [`store`]
/// broadcast `TunnelSubdomainsChanged`). A failure is returned (caller logs +
/// retries); the previous cache is left intact. Concurrent callers are
/// serialized on an in-process lock.
pub fn refresh_once(primary: &str, token: &str) -> Result<(usize, bool), String> {
    let _g = refresh_lock().lock().unwrap_or_else(|p| p.into_inner());
    let map = fetch_map(primary, token)?;
    // Tunnel identity changed (0.45.2): once the daemon moved to another
    // subdomain, a refresh still running for the OLD one (a loop that had
    // not yet seen `stop()`) must not land the old name's map over the new
    // one. The check runs under the same lock as `reset_for_primary`.
    if let Some(expected) = expected_primary_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_deref()
    {
        if expected != map.primary {
            let now = if expected.is_empty() {
                "no subdomain".to_string()
            } else {
                format!("{expected}.{SUBDOMAIN_HOST}")
            };
            return Err(format!(
                "discarded the routing map for {}.{SUBDOMAIN_HOST}: the tunnel now serves {now}",
                map.primary
            ));
        }
    }
    let n = map.targets.len();
    map_event(&map, true);
    persist(&map);
    let changed = store(map);
    Ok((n, changed))
}

// ── On-disk copy (runtime stage H) ────────────────────────────────────────
//
// The routing map used to live only in memory, so a daemon that restarted
// (crash, upgrade, hand-off) routed every nested App host to `UnknownNested`
// until its first control-plane refresh — a 404 window on every restart,
// and forever when the control plane was unreachable. Every map a refresh
// lands is now also written to `~/.k2/tunnel-routes.json` (0600), and boot
// loads it back when it belongs to the subdomain the tunnel serves.

/// `~/.k2/tunnel-routes.json`.
pub fn persisted_path() -> std::path::PathBuf {
    crate::paths::k2_home()
        .join("tunnel-routes.json")
}

/// Write `map` to [`persisted_path`] (tmp+rename, 0600). Best-effort: a
/// failed write only costs the warm start, so it is logged, never raised.
pub fn persist(map: &SubdomainMap) {
    let path = persisted_path();
    let res = (|| -> Result<(), String> {
        let dir = path.parent().ok_or("no parent")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let body = serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?;
        let tmp = dir.join(format!("tunnel-routes.json.tmp.{}", std::process::id()));
        std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    })();
    if let Err(e) = res {
        crate::log_debug!("[tunnel/subdomains] WARN: persist {}: {e}", path.display());
    }
}

/// Boot: load [`persisted_path`] into the cache when it belongs to
/// `primary` (the subdomain in `tunnel.json`). A map for any other primary
/// (the tunnel moved to another name since it was written) is ignored, as
/// is a missing or unreadable file. Returns the number of nested targets
/// loaded (`None` = nothing loaded).
pub fn load_persisted(primary: &str) -> Option<usize> {
    let primary = primary.trim().to_ascii_lowercase();
    if primary.is_empty() {
        return None;
    }
    let raw = std::fs::read(persisted_path()).ok()?;
    let map: SubdomainMap = match serde_json::from_slice(&raw) {
        Ok(m) => m,
        Err(e) => {
            crate::log_debug!("[tunnel/subdomains] ignoring unreadable tunnel-routes.json: {e}");
            return None;
        }
    };
    if map.primary != primary {
        crate::log_debug!(
            "[tunnel/subdomains] ignoring tunnel-routes.json for {:?} (tunnel serves {primary:?})",
            map.primary
        );
        return None;
    }
    let _g = refresh_lock().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(expected) = expected_primary_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_deref()
    {
        if expected != primary {
            return None;
        }
    }
    let n = map.targets.len();
    map_event(&map, false);
    store(map);
    Some(n)
}

// ── `k2 publish` visibility's view of the map (0.46.7) ────────────────────

/// A label K2 made or removed on the control plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelEvent<'a> {
    Created(&'a str),
    Deleted(&'a str),
}

#[derive(Clone, Copy)]
struct VisibilityHooks {
    /// `(map, fetched)`: a map is about to route (`fetched` = from the control
    /// plane, not the copy on disk). Runs before the map lands, so a site that
    /// was public before the upgrade is never private for a moment.
    map: fn(&SubdomainMap, bool),
    label: fn(LabelEvent<'_>),
}

fn visibility_hooks() -> &'static std::sync::RwLock<Option<VisibilityHooks>> {
    static H: std::sync::RwLock<Option<VisibilityHooks>> = std::sync::RwLock::new(None);
    &H
}

/// The daemon's gate (`site_gate`) installs these at boot, before the first map
/// loads. Other users of this crate have none.
pub fn set_visibility_hooks(map: fn(&SubdomainMap, bool), label: fn(LabelEvent<'_>)) {
    *visibility_hooks().write().unwrap_or_else(|p| p.into_inner()) = Some(VisibilityHooks { map, label });
}

fn map_event(map: &SubdomainMap, fetched: bool) {
    let hooks = *visibility_hooks().read().unwrap_or_else(|p| p.into_inner());
    if let Some(h) = hooks {
        (h.map)(map, fetched);
    }
}

fn label_event(e: LabelEvent<'_>) {
    let hooks = *visibility_hooks().read().unwrap_or_else(|p| p.into_inner());
    if let Some(h) = hooks {
        (h.label)(e);
    }
}

/// The primary label the routing cache must belong to, set by
/// [`reset_for_primary`] when the tunnel identity changes. `None` until the
/// first change (then any refresh may land, as before 0.45.2).
fn expected_primary_slot() -> &'static std::sync::Mutex<Option<String>> {
    use std::sync::{Mutex, OnceLock};
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Tunnel identity changed: drop every nested route of the old subdomain
/// and start an empty map for `primary` (empty = no subdomain). Serialized
/// with [`refresh_once`]; from now on a refresh for any other primary is
/// discarded. Broadcasts `TunnelSubdomainsChanged` when the cache changed.
/// Returns `changed`.
pub fn reset_for_primary(primary: &str) -> bool {
    let _g = refresh_lock().lock().unwrap_or_else(|p| p.into_inner());
    let primary = primary.trim().to_ascii_lowercase();
    *expected_primary_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(primary.clone());
    // The plan tier was the old name's: a new name starts unknown.
    *tier_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
    let map = SubdomainMap {
        primary,
        targets: HashMap::new(),
    };
    persist(&map);
    store(map)
}

// ── The plan tier, cached (voice rooms PRD v1.9 §8, S7; vs-live V21) ──────
//
// Gates that ask "is this box Pro?" on a hot path (voice rooms, the Pro
// watch that starts Sew) read this cache instead of a live GET per call.
//
// **Refresh rule.**
// - The connector's subdomain loop refreshes it with the map, every
//   `lease::RENEW_INTERVAL` (60 s) while the tunnel's E2E is on; every other
//   live `GET /subdomains` ([`fetch_account`]: publish's Pro gate, the
//   on-demand refresh route, [`refresh_tier`]) records its reading too.
// - A reading younger than [`TIER_FRESH`] (5 min) is `fresh`.
// - Older, up to [`TIER_GRACE`] (1 h): `stale`. Gates keep its answer, so a
//   control-plane blip never closes voice rooms, and say it is stale.
// - Older than [`TIER_GRACE`], none yet, or for another subdomain:
//   `unknown`. Gates treat unknown as not Pro (fail closed).
// - A tunnel identity change ([`reset_for_primary`]) forgets it.
// Nothing is written to disk: a restarted daemon is `unknown` until the
// loop's first fetch (seconds after the tunnel starts).

/// A tier reading younger than this is current.
pub const TIER_FRESH: Duration = Duration::from_secs(5 * 60);
/// A failed refresh keeps the last reading usable this long.
pub const TIER_GRACE: Duration = Duration::from_secs(60 * 60);

/// One reading of the connected row's plan tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TierReading {
    /// The subdomain it was read for (lowercase).
    pub primary: String,
    /// `"pro"` | `"single"` | `"free"`; `None` when the control plane sent
    /// no tier for the connected row.
    pub tier: Option<String>,
    /// Unix seconds of the fetch.
    pub fetched_at: i64,
}

impl TierReading {
    pub fn is_pro(&self) -> bool {
        self.tier.as_deref() == Some("pro")
    }
}

/// What a gate sees ([`tier_view`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TierView {
    /// Younger than [`TIER_FRESH`].
    Fresh(TierReading),
    /// Between [`TIER_FRESH`] and [`TIER_GRACE`]: still used.
    Stale(TierReading),
    /// None, too old, or for another subdomain: not Pro.
    Unknown,
}

impl TierView {
    /// Pro, by the rule above (unknown is not Pro).
    pub fn is_pro(&self) -> bool {
        match self {
            TierView::Fresh(r) | TierView::Stale(r) => r.is_pro(),
            TierView::Unknown => false,
        }
    }
    /// `fresh` | `stale` | `unknown`.
    pub fn state(&self) -> &'static str {
        match self {
            TierView::Fresh(_) => "fresh",
            TierView::Stale(_) => "stale",
            TierView::Unknown => "unknown",
        }
    }
    pub fn reading(&self) -> Option<&TierReading> {
        match self {
            TierView::Fresh(r) | TierView::Stale(r) => Some(r),
            TierView::Unknown => None,
        }
    }
}

fn tier_slot() -> &'static std::sync::Mutex<Option<TierReading>> {
    static SLOT: std::sync::Mutex<Option<TierReading>> = std::sync::Mutex::new(None);
    &SLOT
}

/// Called when a reading's tier differs from the previous one for the same
/// subdomain (the first reading counts): `(new, previous tier)`.
pub type TierHook = fn(&TierReading, Option<&str>);

fn tier_hook() -> &'static std::sync::RwLock<Option<TierHook>> {
    static H: std::sync::RwLock<Option<TierHook>> = std::sync::RwLock::new(None);
    &H
}

/// The daemon's tier watch installs this at boot (one hook; a second call
/// replaces it).
pub fn set_tier_hook(hook: TierHook) {
    *tier_hook().write().unwrap_or_else(|p| p.into_inner()) = Some(hook);
}

fn tier_listeners() -> &'static std::sync::RwLock<Vec<TierHook>> {
    static L: std::sync::RwLock<Vec<TierHook>> = std::sync::RwLock::new(Vec::new());
    &L
}

/// Another listener for the same tier changes (0.46.16: the "Get this
/// server ready for Apps" card hears a paid plan start). Called after the
/// tier hook. Add each once (at boot).
pub fn add_tier_listener(hook: TierHook) {
    tier_listeners().write().unwrap_or_else(|p| p.into_inner()).push(hook);
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Record a reading taken now ([`fetch_account`] calls this).
pub fn note_tier(primary: &str, tier: Option<String>) {
    note_tier_at(primary, tier, now_unix());
}

/// [`note_tier`] at `now` (unix seconds). A reading for a subdomain the
/// tunnel no longer serves (a fetch that raced a tunnel identity change)
/// is dropped. Fires the tier hook when the tier changed.
pub fn note_tier_at(primary: &str, tier: Option<String>, now: i64) {
    let primary = primary.trim().to_ascii_lowercase();
    if primary.is_empty() {
        return;
    }
    if let Some(expected) = expected_primary_slot().lock().unwrap_or_else(|p| p.into_inner()).as_deref() {
        if expected != primary {
            return;
        }
    }
    let reading = TierReading { primary: primary.clone(), tier, fetched_at: now };
    let previous = {
        let mut slot = tier_slot().lock().unwrap_or_else(|p| p.into_inner());
        let prev = slot.as_ref().filter(|r| r.primary == primary).map(|r| r.tier.clone());
        *slot = Some(reading.clone());
        prev
    };
    let changed = match &previous {
        Some(prev) => *prev != reading.tier,
        None => true,
    };
    if changed {
        let hook = *tier_hook().read().unwrap_or_else(|p| p.into_inner());
        let prev = previous.flatten();
        if let Some(h) = hook {
            h(&reading, prev.as_deref());
        }
        let listeners = tier_listeners().read().unwrap_or_else(|p| p.into_inner()).clone();
        for h in listeners {
            h(&reading, prev.as_deref());
        }
    }
}

/// The last reading for `primary`, however old (`None`: none for it).
pub fn cached_tier(primary: &str) -> Option<TierReading> {
    let primary = primary.trim().to_ascii_lowercase();
    tier_slot().lock().unwrap_or_else(|p| p.into_inner()).clone().filter(|r| r.primary == primary)
}

/// The cached tier for `primary` by the refresh rule. Never a network call.
pub fn tier_view(primary: &str) -> TierView {
    tier_view_at(primary, now_unix())
}

/// [`tier_view`] at `now` (unix seconds).
pub fn tier_view_at(primary: &str, now: i64) -> TierView {
    let Some(r) = cached_tier(primary) else { return TierView::Unknown };
    let age = now.saturating_sub(r.fetched_at).max(0) as u64;
    if age < TIER_FRESH.as_secs() {
        TierView::Fresh(r)
    } else if age < TIER_GRACE.as_secs() {
        TierView::Stale(r)
    } else {
        TierView::Unknown
    }
}

/// One live `GET /subdomains` for the tier alone (a gate that found the
/// cache unknown and may wait on the network, e.g. the Pro watch at boot).
/// Records the reading; a failure leaves the cache as it was.
pub fn refresh_tier(primary: &str, token: &str) -> Result<TierReading, String> {
    fetch_account(primary, token)?;
    cached_tier(primary).ok_or_else(|| "the control plane's answer was for another subdomain".to_string())
}

/// Test-only: forget the cached tier and the hook.
#[cfg(any(test, feature = "test-util"))]
pub fn clear_tier_for_test() {
    *tier_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
    *tier_hook().write().unwrap_or_else(|p| p.into_inner()) = None;
    tier_listeners().write().unwrap_or_else(|p| p.into_inner()).clear();
}

/// Test-only: forget the expected primary so later tests in this binary
/// start from the pre-0.45.2 "accept any refresh" state.
#[cfg(test)]
pub(crate) fn clear_expected_primary_for_test() {
    *expected_primary_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = None;
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host written in brand k2's zone, under this build's box zone (a
    /// fresh box of this brand: `.k2.dev` in brand k2, `.k5.dev` in k5);
    /// `.K2.dev` keeps its capital.
    fn h(host: &str) -> String {
        let z = crate::hosts::ZONE_SUFFIX;
        host.replace(".k2.dev", z).replace(".K2.dev", &format!(".K{}", &z[2..]))
    }

    fn row(label: &str, target: Option<&str>, primary: bool) -> SubdomainRow {
        SubdomainRow {
            label: label.to_string(),
            target: target.map(str::to_string),
            primary,
            ..SubdomainRow::default()
        }
    }

    #[test]
    fn nested_label_only_for_configured_targets() {
        let map = SubdomainMap::from_rows(
            "alice",
            vec![row("alice", None, true), row("jim", Some("127.0.0.1:40000"), false)],
        );
        assert_eq!(map.nested_label(&h("JIM.alice.k2.dev:443")).as_deref(), Some("jim"));
        assert_eq!(map.nested_label(&h("alice.k2.dev")), None, "primary is never an App");
        assert_eq!(map.nested_label(&h("nope.alice.k2.dev")), None, "unknown label");
        assert_eq!(map.nested_label(&h("jim.other.k2.dev")), None);
    }

    #[test]
    fn primary_host_routes_to_daemon() {
        let map = SubdomainMap::from_rows(
            "alice",
            vec![
                row("alice", None, true),
                row("staging", Some("localhost:3000"), false),
            ],
        );
        assert_eq!(map.route_for_host("alice.k2.dev"), Route::Daemon);
        // Case + trailing dot + port are all normalised.
        assert_eq!(map.route_for_host("ALICE.k2.dev:443"), Route::Daemon);
        assert_eq!(map.route_for_host("alice.k2.dev."), Route::Daemon);
    }

    #[test]
    fn configured_nested_label_routes_to_its_port() {
        let map = SubdomainMap::from_rows(
            "alice",
            vec![
                row("alice", None, true),
                row("staging", Some("localhost:3000"), false),
                row("preview", Some("127.0.0.1:8080"), false),
            ],
        );
        assert_eq!(
            map.route_for_host(&h("staging.alice.k2.dev")),
            Route::Internal("localhost:3000".to_string())
        );
        assert_eq!(
            map.route_for_host(&h("preview.alice.k2.dev")),
            Route::Internal("127.0.0.1:8080".to_string())
        );
    }

    #[test]
    fn unknown_nested_label_is_rejected() {
        let map = SubdomainMap::from_rows(
            "alice",
            vec![
                row("alice", None, true),
                row("staging", Some("localhost:3000"), false),
            ],
        );
        // A nested label with no configured target → rejected, NOT daemon
        // (an unprovisioned nested host is not the primary tunnel).
        assert_eq!(
            map.route_for_host(&h("ghost.alice.k2.dev")),
            Route::UnknownNested
        );
    }

    #[test]
    fn primary_row_and_targetless_rows_excluded_from_targets() {
        let map = SubdomainMap::from_rows(
            "alice",
            vec![
                row("alice", Some("daemon"), true), // primary, even if it has a target
                row("nolist", None, false),          // no target → excluded
                row("staging", Some("localhost:3000"), false),
            ],
        );
        assert_eq!(map.targets.len(), 1, "only the one targeted nested row");
        assert!(map.targets.contains_key("staging"));
        assert!(!map.targets.contains_key("alice"));
        assert!(!map.targets.contains_key("nolist"));
        // A targetless nested host falls through to UnknownNested (it IS a
        // nested host, just unprovisioned).
        assert_eq!(map.route_for_host(&h("nolist.alice.k2.dev")), Route::UnknownNested);
    }

    #[test]
    fn empty_or_foreign_host_routes_to_daemon_fail_safe() {
        let map = SubdomainMap::from_rows("alice", vec![row("staging", Some("localhost:3000"), false)]);
        assert_eq!(map.route_for_host(""), Route::Daemon);
        assert_eq!(map.route_for_host("   "), Route::Daemon);
        // A host outside the user's subdomain space → daemon (never strand
        // the primary tunnel over a routing miss).
        assert_eq!(map.route_for_host("someone-else.k2.dev"), Route::Daemon);
        assert_eq!(map.route_for_host("evil.example.com"), Route::Daemon);
    }

    #[test]
    fn no_known_primary_only_exact_target_matches() {
        // Defensive path: if we somehow have targets but no primary label,
        // only an EXACT host match in `targets` proxies; everything else is
        // daemon (we can't classify nesting without the primary).
        let mut targets = HashMap::new();
        targets.insert("staging.alice.k2.dev".to_string(), "localhost:3000".to_string());
        let map = SubdomainMap {
            primary: String::new(),
            targets,
        };
        assert_eq!(
            map.route_for_host("staging.alice.k2.dev"),
            Route::Internal("localhost:3000".to_string())
        );
        assert_eq!(map.route_for_host("alice.k2.dev"), Route::Daemon);
    }

    #[test]
    fn from_rows_lowercases_labels_and_primary() {
        let map = SubdomainMap::from_rows(
            "Alice",
            vec![row("STAGING", Some("localhost:3000"), false)],
        );
        assert_eq!(map.primary, "alice");
        // Lookup is case-insensitive because both store + query lowercase.
        assert_eq!(
            map.route_for_host(&h("Staging.Alice.K2.dev")),
            Route::Internal("localhost:3000".to_string())
        );
    }

    #[test]
    fn parse_control_plane_response_shape() {
        let body = r#"{"subdomains":[
            {"label":"alice","host":"alice.k2.dev","target":"daemon","status":"active","primary":true,"effective":"live"},
            {"label":"staging","host":"staging.alice.k2.dev","target":"localhost:3000","status":"active","primary":false,"effective":"live"}
        ]}"#;
        let parsed: SubdomainsResponse = serde_json::from_str(body).expect("parse");
        let map = SubdomainMap::from_rows("alice", parsed.subdomains);
        assert_eq!(map.targets.len(), 1);
        assert_eq!(
            map.route_for_host(&h("staging.alice.k2.dev")),
            Route::Internal("localhost:3000".to_string())
        );
        assert_eq!(map.route_for_host(&h("alice.k2.dev")), Route::Daemon);
    }

    #[test]
    fn control_plane_base_default_and_override() {
        let _g = crate::themes::HOME_LOCK.lock();
        // Guards nest LIFO; the original value is restored on drop.
        let _unset = crate::test_env::EnvVar::remove(CONTROL_PLANE_BASE_ENV);
        assert_eq!(control_plane_base(), DEFAULT_CONTROL_PLANE_BASE);
        let _custom = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, "http://127.0.0.1:9999/");
        // Trailing slash trimmed.
        assert_eq!(control_plane_base(), "http://127.0.0.1:9999");
        let _blank = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, "   ");
        assert_eq!(control_plane_base(), DEFAULT_CONTROL_PLANE_BASE);
    }

    /// The bases to try: the switch off, the base alone (as before); on,
    /// connect.k5.dev after connect.k2.dev; an override alone either way.
    #[test]
    fn control_plane_bases_add_the_k5_twin_only_with_the_switch_on() {
        use crate::control_hosts::SWITCH_ENV;
        let _unset = crate::test_env::EnvVar::remove(CONTROL_PLANE_BASE_ENV);
        let with = |on: bool| -> Vec<String> {
            std::iter::once(DEFAULT_CONTROL_PLANE_BASE)
                .chain(crate::control_hosts::twins_now(crate::hosts::CONNECT_FALLBACKS, on))
                .map(str::to_string)
                .collect()
        };
        let k2 = crate::brand::BRAND_ID == "k2";
        {
            let _off = crate::test_env::EnvVar::set(SWITCH_ENV, "0");
            assert_eq!(control_plane_bases().all(), with(false).as_slice());
            if k2 {
                assert_eq!(control_plane_bases().all(), ["https://connect.k2.dev"]);
            }
        }
        let _on = crate::test_env::EnvVar::set(SWITCH_ENV, "1");
        assert_eq!(control_plane_bases().all(), with(true).as_slice());
        if k2 {
            assert_eq!(control_plane_bases().all(), ["https://connect.k2.dev", "https://connect.k5.dev"]);
        }
        let _custom = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, "http://127.0.0.1:9999/");
        assert_eq!(control_plane_bases().all(), ["http://127.0.0.1:9999"]);
    }

    /// Through a real call: with the switch on, a base that doesn't
    /// connect moves on, and an HTTP 500 from the first base is the answer
    /// (the next is never asked). `InOrder` is built by hand here: the
    /// k5 twin itself is never dialed from a test.
    #[test]
    fn a_control_plane_call_moves_on_only_when_a_base_fails_to_connect() {
        use crate::control_hosts::InOrder;
        use std::io::{Read as _, Write as _};
        fn serve(status: &'static str) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let url = format!("http://{}", l.local_addr().expect("addr"));
            let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let h = hits.clone();
            std::thread::spawn(move || {
                for s in l.incoming() {
                    let Ok(mut s) = s else { continue };
                    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf);
                    h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
                }
            });
            (url, hits)
        }
        // Reserved and refused while the guard lives (docs/testing.md
        // rule 8): held to the end of the test.
        let closed_port = crate::test_env::ClosedPort::new();
        let closed = format!("http://127.0.0.1:{}", closed_port.port());
        let client = http_client().expect("client");
        let call = |bases: &InOrder| {
            bases.send(|b| client.get(format!("{b}/subdomains")).send()).map(|r| r.status().as_u16())
        };
        let (ok, ok_hits) = serve("200 OK");
        assert_eq!(call(&InOrder::new(vec![closed.clone(), ok.clone()])).expect("moves on"), 200);
        assert_eq!(ok_hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let (bad, bad_hits) = serve("500 Internal Server Error");
        assert_eq!(call(&InOrder::new(vec![bad, ok])).expect("an answer"), 500);
        assert_eq!(bad_hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(ok_hits.load(std::sync::atomic::Ordering::SeqCst), 1, "a 500 must not move on to the twin");
    }

    #[test]
    fn fetch_map_empty_token_is_error() {
        let err = fetch_map("alice", "  ").expect_err("empty token must error");
        assert!(err.contains("no tunnel bearer token"), "got: {err}");
    }

    #[test]
    fn fetch_map_hits_subdomains_endpoint_with_bearer() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let _ = tx.send(req);
                let body = r#"{"subdomains":[{"label":"staging","target":"localhost:3000","primary":false}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let _g = crate::themes::HOME_LOCK.lock();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));

        let map = fetch_map("alice", "tok_abc").expect("fetch must succeed");

        drop(cp);

        let req = rx.recv_timeout(Duration::from_secs(5)).expect("server saw a request");
        assert!(req.starts_with("GET /subdomains "), "must GET /subdomains:\n{req}");
        // reqwest lowercases header names on the wire — match case-insensitively.
        assert!(
            req.to_ascii_lowercase().contains("authorization: bearer tok_abc"),
            "must send bearer token:\n{req}"
        );
        assert_eq!(
            map.route_for_host(&h("staging.alice.k2.dev")),
            Route::Internal("localhost:3000".to_string())
        );
    }

    #[test]
    fn fetch_map_non_2xx_is_error() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let body = r#"{"error":"pro_required"}"#;
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let _g = crate::themes::HOME_LOCK.lock();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));
        let err = fetch_map("alice", "tok").expect_err("403 must be an error");
        drop(cp);
        assert!(
            err.contains("pro_required") || err.contains("HTTP 403"),
            "got: {err}"
        );
    }

    #[test]
    fn global_cache_defaults_empty_and_stores() {
        // Default cache routes everything to the daemon (no nested targets).
        // NOTE: process-global; this test only asserts the store/load round
        // trip with a sentinel it sets itself. Every test that touches the
        // global cache (this one + `refresh_once_reports_changed`) serializes
        // on HOME_LOCK so the change-detection asserts can't race a parallel
        // store, and each resets the cache to default before returning.
        let _g = crate::themes::HOME_LOCK.lock();
        let map = SubdomainMap::from_rows("alice", vec![row("staging", Some("localhost:3000"), false)]);
        // Landing a DIFFERENT map reports changed (→ store() broadcasts)…
        assert!(
            swap_and_changed(map.clone()),
            "sentinel map must differ from the previously-cached map"
        );
        // …and re-landing the IDENTICAL map does not — the steady-state
        // refresh tick (same map every lease interval) must stay silent.
        assert!(
            !swap_and_changed(map.clone()),
            "re-storing an identical map must NOT report a change"
        );
        let loaded = current();
        assert_eq!(loaded.route_for_host(&h("staging.alice.k2.dev")), Route::Internal("localhost:3000".to_string()));
        // Reset to empty so we don't bleed into other tests in this binary
        // (the reset itself is a change — the map goes sentinel → empty).
        assert!(swap_and_changed(SubdomainMap::default()));
        assert_eq!(current().route_for_host(&h("staging.alice.k2.dev")), Route::Daemon);
    }

    /// `refresh_once` = fetch + store + report: the first landing of a map
    /// with a nested target is CHANGED (the broadcast path fires); an
    /// identical re-fetch (the steady state, and the on-demand route hit
    /// right after a periodic tick) reports UNCHANGED. This is the seam the
    /// `/cli/tunnel/subdomains/refresh` route returns to its caller.
    #[test]
    fn refresh_once_reports_changed_then_unchanged() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            // Serve the SAME body to two sequential fetches.
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept() else { return };
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let body = r#"{"subdomains":[{"label":"refr","target":"localhost:4100","primary":false}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        // HOME_LOCK serializes both the env-var override and the global
        // cache against the other cache-touching test.
        let _g = crate::themes::HOME_LOCK.lock();
        // refresh_once persists the landed map under ~/.k2 (stage H): a
        // temp HOME keeps the test off the real one.
        let _home = crate::test_env::TempHome::new();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));

        // Known baseline: empty cache (result intentionally ignored — the
        // prior state is whatever the last test left; we only need EMPTY now).
        clear_expected_primary_for_test();
        let _ = swap_and_changed(SubdomainMap::default());

        let first = refresh_once("alice", "tok_refresh");
        let second = refresh_once("alice", "tok_refresh");
        let persisted: SubdomainMap = serde_json::from_slice(
            &std::fs::read(crate::paths::k2_home().join("tunnel-routes.json"))
                .expect("refresh must persist the landed map"),
        )
        .expect("persisted map parses");
        assert_eq!(persisted.primary, "alice");
        assert_eq!(
            persisted.targets.get("refr").map(String::as_str),
            Some("localhost:4100")
        );

        drop(cp);

        assert_eq!(first.expect("first refresh must succeed"), (1, true), "empty → 1 target is a change");
        assert_eq!(second.expect("second refresh must succeed"), (1, false), "identical re-fetch must be unchanged");
        assert_eq!(
            current().route_for_host(&h("refr.alice.k2.dev")),
            Route::Internal("localhost:4100".to_string())
        );
        // Reset so we don't bleed into other tests in this binary.
        let _ = swap_and_changed(SubdomainMap::default());
    }

    /// Relay name binding: the shape k2-connect's `GET /subdomains` really
    /// sends (`SubdomainView`: no `connected` key; `primary` marks the row
    /// the token belongs to). Nested rows and the request never confirm.
    #[test]
    fn the_confirmed_label_is_the_primary_row_of_the_real_answer() {
        let parse = |body: &str| serde_json::from_str::<SubdomainsResponse>(body).unwrap().subdomains;
        let real = parse(
            r#"{"subdomains":[
                {"label":"jim","host":"jim.alice.k2.dev","target":"localhost:3000","status":"active","cert_status":"issued","tier":"pro","primary":false,"effective":"active"},
                {"label":"alice","host":"alice.k2.dev","target":null,"status":"active","cert_status":"issued","tier":"pro","primary":true,"effective":"active"}
            ]}"#,
        );
        assert_eq!(confirmed_of(&real).as_deref(), Some("alice"));
        // A row marked as the token's counts when no row is primary.
        let marked = parse(r#"{"subdomains":[{"label":"other"},{"label":"Box-1","connected":true}]}"#);
        assert_eq!(confirmed_of(&marked).as_deref(), Some("box-1"));
        // Nothing says whose it is, or two rows claim it: no guess.
        assert_eq!(confirmed_of(&parse(r#"{"subdomains":[{"label":"a"},{"label":"b"}]}"#)), None);
        assert_eq!(confirmed_of(&parse(r#"{"subdomains":[{"label":"a","primary":true},{"label":"b","primary":true}]}"#)), None);
        assert_eq!(confirmed_of(&parse(r#"{"subdomains":[]}"#)), None);
    }

    #[test]
    fn fetch_account_reads_connected_row_tier() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let body = r#"{"subdomains":[
                    {"label":"alice","primary":true,"connected":true,"tier":"pro"},
                    {"label":"staging","target":"localhost:3000","primary":false,"tier":"pro"}
                ]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let _g = crate::themes::HOME_LOCK.lock();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));
        let acct = fetch_account("alice", "tok");
        drop(cp);
        let acct = acct.expect("fetch_account");
        assert_eq!(acct.tier.as_deref(), Some("pro"));
        assert_eq!(
            acct.map.route_for_host(&h("staging.alice.k2.dev")),
            Route::Internal("localhost:3000".to_string())
        );
    }

    #[test]
    fn map_cp_error_dresses_known_codes() {
        assert!(map_cp_error(403, r#"{"error":"pro_required"}"#).starts_with("pro_required"));
        assert!(map_cp_error(400, r#"{"error":"bad_label"}"#).contains("lowercase"));
        assert!(map_cp_error(409, r#"{"error":"label_taken"}"#).starts_with("label_taken"));
        assert!(map_cp_error(400, r#"{"error":"primary_undeletable"}"#)
            .starts_with("primary_undeletable"));
        assert!(map_cp_error(403, r#"{"error":"nope"}"#).contains("HTTP 403"));
    }

    #[test]
    fn create_subdomain_posts_json_with_bearer() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let _ = tx.send(req);
                let body = r#"{"label":"web","host":"web.alice.k2.dev"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let _g = crate::themes::HOME_LOCK.lock();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));
        create_subdomain("tok_write", "web", "127.0.0.1:3000").expect("create");
        drop(cp);
        let req = rx.recv_timeout(Duration::from_secs(5)).expect("saw POST");
        assert!(req.starts_with("POST /subdomains "), "must POST /subdomains:\n{req}");
        assert!(
            req.to_ascii_lowercase()
                .contains("authorization: bearer tok_write"),
            "must send bearer:\n{req}"
        );
        assert!(req.contains(r#""label":"web""#), "body:\n{req}");
        assert!(req.contains(r#""target":"127.0.0.1:3000""#), "body:\n{req}");
    }

    #[test]
    fn point_and_delete_hit_label_path() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept() else { return };
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let _ = tx.send(req);
                let body = "{}";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let _g = crate::themes::HOME_LOCK.lock();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));
        point_subdomain("tok", "web", "127.0.0.1:4000").expect("point");
        delete_subdomain("tok", "web").expect("delete");
        drop(cp);
        let put = rx.recv_timeout(Duration::from_secs(5)).expect("PUT");
        let del = rx.recv_timeout(Duration::from_secs(5)).expect("DELETE");
        assert!(put.starts_with("PUT /subdomains/web "), "got:\n{put}");
        assert!(del.starts_with("DELETE /subdomains/web "), "got:\n{del}");
    }

    #[test]
    fn create_maps_pro_required() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let body = r#"{"error":"pro_required"}"#;
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let _g = crate::themes::HOME_LOCK.lock();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));
        let err = create_subdomain("tok", "web", "127.0.0.1:1").expect_err("403");
        drop(cp);
        assert!(err.contains("pro_required"), "got: {err}");
        assert!(err.contains(&crate::hosts::dashboard_link(" (", ")")), "got: {err}");
    }

    /// Stage H: boot loads the persisted map only for the subdomain the
    /// tunnel serves now, so a restarted daemon routes nested Apps at once.
    #[test]
    fn load_persisted_only_for_the_current_primary() {
        let _g = crate::themes::HOME_LOCK.lock();
        let _home = crate::test_env::TempHome::new();
        clear_expected_primary_for_test();
        let _ = swap_and_changed(SubdomainMap::default());
        assert_eq!(load_persisted("alice"), None, "no file → nothing loaded");

        let mut targets = HashMap::new();
        targets.insert("app".to_string(), "localhost:4321".to_string());
        persist(&SubdomainMap {
            primary: "alice".into(),
            targets,
        });
        assert_eq!(load_persisted("other"), None, "another primary is ignored");
        assert_eq!(
            current().route_for_host(&h("app.alice.k2.dev")),
            Route::Daemon,
            "nothing loaded yet: no primary known → daemon"
        );
        assert_eq!(load_persisted("Alice"), Some(1));
        assert_eq!(
            current().route_for_host(&h("app.alice.k2.dev")),
            Route::Internal("localhost:4321".to_string())
        );

        std::fs::write(persisted_path(), b"{not json").expect("corrupt");
        let _ = swap_and_changed(SubdomainMap::default());
        assert_eq!(load_persisted("alice"), None, "unreadable file is ignored");
        let _ = swap_and_changed(SubdomainMap::default());
    }

    // ── the cached plan tier (voice rooms PRD v1.9 §8, S7) ───────────────

    static HOOK_SEEN: std::sync::Mutex<Vec<(String, Option<String>, Option<String>)>> = std::sync::Mutex::new(Vec::new());

    fn record_hook(r: &TierReading, prev: Option<&str>) {
        HOOK_SEEN.lock().unwrap().push((r.primary.clone(), r.tier.clone(), prev.map(str::to_string)));
    }

    static LISTENER_SEEN: std::sync::Mutex<Vec<(Option<String>, Option<String>)>> = std::sync::Mutex::new(Vec::new());

    fn record_listener(r: &TierReading, prev: Option<&str>) {
        LISTENER_SEEN.lock().unwrap().push((r.tier.clone(), prev.map(str::to_string)));
    }

    /// A listener hears the same changes as the hook, after it, with the old
    /// tier; a reading with the same tier reaches neither.
    #[test]
    fn a_tier_listener_hears_each_change_beside_the_hook() {
        let _g = crate::themes::HOME_LOCK.lock();
        let _home = crate::test_env::TempHome::new();
        clear_expected_primary_for_test();
        clear_tier_for_test();
        HOOK_SEEN.lock().unwrap().clear();
        LISTENER_SEEN.lock().unwrap().clear();
        set_tier_hook(record_hook);
        add_tier_listener(record_listener);
        let t0 = 1_800_000_000;
        note_tier_at("alice", Some("free".into()), t0);
        note_tier_at("alice", Some("free".into()), t0 + 60);
        note_tier_at("alice", Some("single".into()), t0 + 120);
        assert_eq!(
            *LISTENER_SEEN.lock().unwrap(),
            vec![(Some("free".to_string()), None), (Some("single".to_string()), Some("free".to_string()))]
        );
        assert_eq!(HOOK_SEEN.lock().unwrap().len(), 2, "the hook still fires");
        clear_tier_for_test();
        note_tier_at("alice", Some("pro".into()), t0 + 180);
        assert_eq!(LISTENER_SEEN.lock().unwrap().len(), 2, "cleared: no listener");
    }

    /// The refresh rule: fresh under 5 min, stale (still used) up to 1 h,
    /// then unknown = not Pro; another subdomain is unknown; the hook fires
    /// only when the tier changes; a tunnel identity change forgets it; a
    /// reading for a name the tunnel no longer serves is dropped.
    #[test]
    fn the_cached_tier_follows_the_refresh_rule() {
        let _g = crate::themes::HOME_LOCK.lock();
        let _home = crate::test_env::TempHome::new();
        clear_expected_primary_for_test();
        clear_tier_for_test();
        HOOK_SEEN.lock().unwrap().clear();
        set_tier_hook(record_hook);
        let t0 = 1_800_000_000;
        assert_eq!(tier_view_at("alice", t0), TierView::Unknown, "nothing read yet");
        assert!(!tier_view_at("alice", t0).is_pro(), "unknown is not Pro");

        note_tier_at("Alice", Some("pro".into()), t0);
        let v = tier_view_at("alice", t0 + 10);
        assert!(matches!(v, TierView::Fresh(_)) && v.is_pro(), "{v:?}");
        assert_eq!(v.state(), "fresh");
        assert_eq!(v.reading().map(|r| r.fetched_at), Some(t0));
        let stale = tier_view_at("alice", t0 + TIER_FRESH.as_secs() as i64);
        assert_eq!(stale.state(), "stale");
        assert!(stale.is_pro(), "a stale Pro reading is still Pro (a control-plane blip closes nothing)");
        let old = tier_view_at("alice", t0 + TIER_GRACE.as_secs() as i64);
        assert_eq!(old, TierView::Unknown, "past the grace: unknown");
        assert!(!old.is_pro());
        assert_eq!(tier_view_at("other", t0 + 10), TierView::Unknown, "another subdomain");

        // The same tier again: no hook. A change: the hook, with the old tier.
        note_tier_at("alice", Some("pro".into()), t0 + 60);
        note_tier_at("alice", Some("free".into()), t0 + 120);
        assert!(!tier_view_at("alice", t0 + 130).is_pro(), "downgrade seen on the next reading");
        note_tier_at("alice", None, t0 + 180);
        assert_eq!(tier_view_at("alice", t0 + 190).reading().and_then(|r| r.tier.clone()), None);
        assert_eq!(
            *HOOK_SEEN.lock().unwrap(),
            vec![
                ("alice".to_string(), Some("pro".to_string()), None),
                ("alice".to_string(), Some("free".to_string()), Some("pro".to_string())),
                ("alice".to_string(), None, Some("free".to_string())),
            ]
        );

        // A tunnel identity change forgets it; a late reading for the old
        // name is dropped.
        note_tier_at("alice", Some("pro".into()), t0 + 200);
        reset_for_primary("newname");
        assert_eq!(cached_tier("alice"), None);
        note_tier_at("alice", Some("pro".into()), t0 + 210);
        assert_eq!(cached_tier("alice"), None, "a reading for the old name is dropped");
        note_tier_at("newname", Some("single".into()), t0 + 220);
        assert_eq!(cached_tier("newname").and_then(|r| r.tier), Some("single".to_string()));

        clear_expected_primary_for_test();
        clear_tier_for_test();
        let _ = swap_and_changed(SubdomainMap::default());
    }

    /// Every live `GET /subdomains` ([`fetch_account`], so the refresh loop
    /// and [`refresh_tier`] too) records the connected row's tier.
    #[test]
    fn a_live_fetch_records_the_tier() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for body in [
                r#"{"subdomains":[{"label":"alice","primary":true,"tier":"pro","connected":true}]}"#,
                r#"{"subdomains":[{"label":"alice","primary":true,"tier":"free","connected":true}]}"#,
            ] {
                let Ok((mut sock, _)) = listener.accept() else { return };
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let _g = crate::themes::HOME_LOCK.lock();
        let _home = crate::test_env::TempHome::new();
        let cp = crate::test_env::EnvVar::set(CONTROL_PLANE_BASE_ENV, format!("http://127.0.0.1:{port}"));
        clear_expected_primary_for_test();
        clear_tier_for_test();
        let a = fetch_account("alice", "tok_tier").expect("first fetch");
        assert_eq!(a.tier.as_deref(), Some("pro"));
        let v = tier_view("alice");
        assert!(matches!(v, TierView::Fresh(_)) && v.is_pro(), "{v:?}");
        let r = refresh_tier("alice", "tok_tier").expect("second fetch");
        assert_eq!(r.tier.as_deref(), Some("free"));
        assert!(!tier_view("alice").is_pro(), "the downgrade is cached at once");
        drop(cp);
        clear_tier_for_test();
    }

    // ── multi-zone A4a: routing over this box's names ──

    fn alice_map() -> SubdomainMap {
        let mut targets = HashMap::new();
        targets.insert("x".to_string(), "127.0.0.1:9001".to_string());
        SubdomainMap { primary: "alice".to_string(), targets }
    }

    fn own() -> Vec<String> {
        vec!["alice.partner.example".to_string(), "alice.k2.dev".to_string()]
    }

    /// Every name in the list is the daemon; a label under any of them
    /// goes to its target, in every zone; another box's label and
    /// look-alikes are not under this box (the TLS door closes them first).
    #[test]
    fn routing_over_the_list_matches_every_zone_exactly() {
        let m = alice_map();
        let o = own();
        let x = Route::Internal("127.0.0.1:9001".to_string());
        assert_eq!(m.route_among("alice.partner.example", &o), Route::Daemon);
        assert_eq!(m.route_among("ALICE.partner.example.:443", &o), Route::Daemon);
        assert_eq!(m.route_among("alice.k2.dev", &o), Route::Daemon);
        assert_eq!(m.route_among("x.alice.partner.example", &o), x);
        assert_eq!(m.route_among("x.alice.k2.dev", &o), x);
        assert_eq!(m.route_among("y.alice.partner.example", &o), Route::UnknownNested);
        assert_eq!(m.route_among("", &o), Route::Daemon);
        for other in ["x.bob.partner.example", "x.xalice.partner.example", "x.alice.partner.example.evil.example"] {
            assert_eq!(m.route_among(other, &o), Route::Daemon, "{other}: not under this box, never a target");
            assert_eq!(m.nested_label_among(other, &o), None, "{other}");
        }
        assert_eq!(m.nested_label_among("x.alice.partner.example", &o).as_deref(), Some("x"));
        assert_eq!(m.nested_label_among("x.alice.k2.dev", &o).as_deref(), Some("x"));
        assert_eq!(m.nested_label_among("alice.partner.example", &o), None);
        assert_eq!(m.nested_label_among("y.alice.partner.example", &o), None, "no target");
    }

    /// With the switch off (a k2.dev box, no list), the public methods are
    /// today's rules exactly; with a partner list held (on by itself) they
    /// follow the list.
    #[test]
    fn routing_follows_the_switch() {
        crate::tunnel::test_support::with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            let m = alice_map();
            let x = Route::Internal("127.0.0.1:9001".to_string());
            for host in ["alice.k2.dev", "x.alice.k2.dev", "y.alice.k2.dev", "x.alice.partner.example", "bob.k2.dev", ""] {
                assert_eq!(m.route_for_host(host), m.route_for_host_built(host), "{host}");
                assert_eq!(m.nested_label(host), m.nested_label_built(host), "{host}");
                assert_eq!(m.is_nested_name(host), m.is_nested_name_built(host), "{host}");
            }
            assert_eq!(m.route_for_host("x.alice.partner.example"), Route::Daemon, "off: not a k2.dev name");
            assert!(!m.is_nested_name("x.alice.partner.example"));

            let cfg = crate::tunnel::config::TunnelConfig { token: "k2c_route".to_string(), ..Default::default() };
            let body = r#"{"names":[{"zone":"k2.dev","fqdn":"alice.k2.dev","features":{"e2e":true}},{"zone":"partner.example","fqdn":"alice.partner.example","features":{"e2e":true}}],"primaryZone":"partner.example","namesVersion":1,"namesStatus":"ok"}"#;
            assert_eq!(
                crate::tunnel::names::apply_json_for_test(body, &cfg),
                crate::tunnel::names::ApplyOutcome::Replaced
            );
            assert_eq!(m.route_for_host("x.alice.partner.example"), x);
            assert_eq!(m.route_for_host("alice.partner.example"), Route::Daemon);
            assert_eq!(m.nested_label("x.alice.partner.example").as_deref(), Some("x"));
            assert!(m.is_nested_name("x.alice.partner.example"));
            assert!(!m.is_nested_name("x.bob.partner.example"));
            assert_eq!(m.route_for_host("x.alice.k2.dev"), x, "the k2.dev name in the list still routes");
            crate::tunnel::names::reset_for_test();
        });
    }
}
