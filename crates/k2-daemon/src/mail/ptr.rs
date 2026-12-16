//! `GET|POST /cli/mail/ptr` (show) and `POST /cli/mail/ptr/set`.
//!
//! Show: origin IPv4 (what-is-my-ip), live rDNS, HELO from
//! `mail_server.hostname`, A of that hostname, and alignment flags.
//! No OVH on the box. Never a K2 relay.
//!
//! Relay guard (0.46.6): both verbs refuse an origin that is ANY relay
//! this box knows about — `relay_list::guard_hosts` (what the tunnel
//! dials, what `tunnel.json` stores, what k2.dev served and marked
//! active, `relay.k2.dev`, the old baked relays), each name resolved
//! here. `set` also refuses while a relay name won't resolve
//! (`relay_check`, retry), because pointing a relay's reverse DNS at a
//! customer is not cheap to undo; `show` only notes it (`relayCheck`).
//!
//! Set: normalize hostname (same as enable), refuse unless public A
//! includes origin, Stalwart `set_server_hostname` + UPDATE
//! `mail_server.hostname`, `ReloadSettings` (the running server keeps its
//! old banner, EHLO and MTA-STS policy without it; one restart only if it's
//! refused), the default-certificate check (the name just became the primary
//! mail host), then CP `POST /api/dns/ptr` via
//! `dns::proxy` Bearer k2c_. Do not call CP if HELO fails. Do not use
//! raw `map_proxy_response` (it maps 501→502) — surface CP 501
//! `ptr_provider` and 403 tunnel_only/unbound as-is.
//!
//! Extra-gate is the quota pattern (`is_mail_manage_surface` +
//! `post_allowed`). GET `/cli/mail/ptr/set` → 405.

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr};

use crate::cli_response::CliResponse;
use crate::dns::proxy::{self, DnsHttpResponse};
use crate::mail::dns_verify::{DnsError, DnsResolver, SystemResolver};
use crate::mail::preflight::{PreflightEnv, RealPreflightEnv};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// The relays this box knows about, resolved: never treated as the origin
/// for PTR/HELO (0.46.6, PRD relay-default-and-ptr-guard D11–D14).
#[derive(Debug, Default)]
pub(crate) struct RelaySet {
    /// Relay IPv4 → the relay host it came from (an IP literal or a name).
    ips: BTreeMap<Ipv4Addr, String>,
    /// Relay names that did not resolve right now.
    unresolved: Vec<String>,
}

impl RelaySet {
    /// Resolve `hosts` with the PTR verbs' own resolver. IPv4 literals
    /// count as they are; IPv6 literals are skipped (the origin is IPv4).
    pub(crate) fn resolve(hosts: &[String], resolver: &dyn DnsResolver) -> Self {
        let mut set = RelaySet::default();
        for host in hosts {
            let host = host.trim();
            if host.is_empty() {
                continue;
            }
            match host.parse::<IpAddr>() {
                Ok(IpAddr::V4(ip)) => {
                    set.ips.entry(ip).or_insert_with(|| host.to_string());
                }
                Ok(IpAddr::V6(_)) => {}
                Err(_) => match resolver.a(host) {
                    Ok(ips) if !ips.is_empty() => {
                        for ip in ips {
                            set.ips.entry(ip).or_insert_with(|| host.to_string());
                        }
                    }
                    _ => {
                        if !set.unresolved.iter().any(|u| u.eq_ignore_ascii_case(host)) {
                            set.unresolved.push(host.to_string());
                        }
                    }
                },
            }
        }
        set
    }

    /// The relay host `ip` belongs to, if it is a relay.
    fn relay_of(&self, ip: &Ipv4Addr) -> Option<&str> {
        self.ips.get(ip).map(String::as_str)
    }
}

/// Every relay host this box knows about (D11), read WITHOUT the vault
/// token (D12: never the keychain). A missing `tunnel.json` is the
/// default config (the default name and the old relays still count); an
/// unreadable one still yields the in-memory and built-in relays.
fn relay_hosts() -> Vec<String> {
    use k2_core::tunnel::{config, relay_list};
    let cfg = match config::load_without_token() {
        Ok(c) => c,
        Err(e) => {
            k2_core::log_debug!(
                "[mail/ptr] relay guard: tunnel.json unreadable ({e}); guarding the built-in and in-memory relays"
            );
            config::TunnelConfig::default()
        }
    };
    relay_list::guard_hosts(&cfg)
        .into_iter()
        .map(|r| r.host)
        .collect()
}

fn err_json(status: &'static str, code: &str, hint: String) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": code, "hint": hint },
        })
        .to_string(),
    }
}

fn http_status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        201 => "201 Created",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        409 => "409 Conflict",
        422 => "422 Unprocessable Entity",
        429 => "429 Too Many Requests",
        501 => "501 Not Implemented",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        _ if (500..600).contains(&code) => "502 Bad Gateway",
        _ => "502 Bad Gateway",
    }
}

/// Map a CP PTR response without `map_proxy_response` (which collapses
/// 501 → 502). Preserves 501 `ptr_provider` and 403 tunnel_only/unbound.
pub(crate) fn map_ptr_cp_response(resp: &DnsHttpResponse) -> CliResponse {
    match resp.status {
        200 | 201 => {
            let body = if resp.body.trim_start().starts_with('{')
                || resp.body.trim_start().starts_with('[')
            {
                resp.body.clone()
            } else {
                serde_json::json!({ "ok": true, "body": resp.body }).to_string()
            };
            CliResponse {
                status: http_status_line(resp.status),
                content_type: "application/json",
                body,
            }
        }
        501 => {
            // Pass CP JSON through (code/provider/hint).
            let body = if resp.body.trim_start().starts_with('{') {
                resp.body.clone()
            } else {
                serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "ptr_provider",
                        "hint": resp.body.trim(),
                    }
                })
                .to_string()
            };
            CliResponse {
                status: "501 Not Implemented",
                content_type: "application/json",
                body,
            }
        }
        403 => {
            let body = if resp.body.trim_start().starts_with('{') {
                resp.body.clone()
            } else {
                serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "forbidden",
                        "hint": resp.body.trim(),
                    }
                })
                .to_string()
            };
            CliResponse {
                status: "403 Forbidden",
                content_type: "application/json",
                body,
            }
        }
        401 => err_json(
            "401 Unauthorized",
            "unauthorized",
            "tunnel token rejected by PTR API — sign in to your account in Settings → Network → Server handle again".into(),
        ),
        404 => {
            // k2.dev answers JSON 404 (`route_missing`, or a servers-row
            // miss); that passes through. A non-JSON 404 (an HTML page)
            // tells us only that k2.dev had no such page.
            let body = if resp.body.trim_start().starts_with('{') {
                resp.body.clone()
            } else {
                let hint = "k2.dev returned 404 (not JSON) — the PTR route may be missing \
                            on this k2.dev, or there is no K2X servers row for this box";
                serde_json::json!({
                    "ok": false,
                    "error": { "code": "not_found", "hint": hint },
                })
                .to_string()
            };
            CliResponse {
                status: "404 Not Found",
                content_type: "application/json",
                body,
            }
        }
        409 => {
            let body = if resp.body.trim_start().starts_with('{') {
                resp.body.clone()
            } else {
                serde_json::json!({
                    "ok": false,
                    "error": {
                        "code": "conflict",
                        "hint": parse_cp_hint(&resp.body).unwrap_or_else(|| resp.body.clone()),
                    }
                })
                .to_string()
            };
            CliResponse {
                status: "409 Conflict",
                content_type: "application/json",
                body,
            }
        }
        429 => err_json(
            "429 Too Many Requests",
            "rate_limited",
            "PTR change rate limit reached — retry in a few minutes".into(),
        ),
        s => {
            let hint = parse_cp_hint(&resp.body)
                .unwrap_or_else(|| format!("PTR API error (HTTP {s})"));
            err_json(http_status_line(s), "upstream", hint)
        }
    }
}

fn parse_cp_hint(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    v.pointer("/error/hint")
        .and_then(|h| h.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            v.get("error")
                .and_then(|e| e.as_str())
                .map(|s| s.to_string())
        })
        .or_else(|| {
            v.get("hint")
                .and_then(|h| h.as_str())
                .map(|s| s.to_string())
        })
}

fn mail_hostname() -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    crate::mail::domains::server_info(&conn)
        .and_then(|i| i.hostname)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn persist_hostname(hostname: &str) -> Result<(), String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let n = conn
        .execute(
            "UPDATE mail_server SET hostname = ?1, updated_at = ?2 WHERE id = 1",
            rusqlite::params![hostname, now],
        )
        .map_err(|e| format!("mail_server hostname update: {e}"))?;
    if n == 0 {
        return Err(
            "mail_server row missing — enable hostmail before ptr set".to_string(),
        );
    }
    Ok(())
}

fn origin_ipv4(env: &dyn PreflightEnv, relays: &RelaySet) -> Result<Ipv4Addr, CliResponse> {
    let raw = env.public_ip().ok_or_else(|| {
        err_json(
            "502 Bad Gateway",
            "origin_ip",
            "could not determine origin IPv4 (checkip.amazonaws.com / ipify)".into(),
        )
    })?;
    let ip: Ipv4Addr = raw.trim().parse().map_err(|_| {
        err_json(
            "502 Bad Gateway",
            "origin_ip",
            format!("public IP probe returned non-IPv4: {raw}"),
        )
    })?;
    if let Some(relay) = relays.relay_of(&ip) {
        return Err(err_json(
            "502 Bad Gateway",
            "origin_ip",
            format!(
                "origin IPv4 {ip} is a {PRODUCT_NAME} relay ({relay}) — refuse (PTR must be this box's \
                 own public address, never a relay)"
            ),
        ));
    }
    Ok(ip)
}

/// `set` only: a relay name that won't resolve right now means the guard
/// can't be sure the origin is not that relay — refuse, retryable.
fn require_relays_resolved(relays: &RelaySet) -> Result<(), CliResponse> {
    if relays.unresolved.is_empty() {
        return Ok(());
    }
    Err(err_json(
        "502 Bad Gateway",
        "relay_check",
        format!(
            "could not resolve relay name {}; retry (nothing was changed: Stalwart and \
             k2.dev were not called)",
            relays.unresolved.join(", ")
        ),
    ))
}

fn normalize_hostname(raw: &str) -> Result<String, CliResponse> {
    match k2_core::mail_domain::normalize_mail_domain(raw) {
        Ok(h) => Ok(h),
        Err(e) => Err(err_json(
            "400 Bad Request",
            "usage",
            format!("invalid hostname: {e}"),
        )),
    }
}

fn eq_host(a: &str, b: &str) -> bool {
    a.trim()
        .trim_end_matches('.')
        .eq_ignore_ascii_case(b.trim().trim_end_matches('.'))
}

/// Build the show payload (injectable resolver + origin).
pub(crate) fn ptr_show_json(
    origin: Ipv4Addr,
    helo: Option<&str>,
    resolver: &dyn DnsResolver,
) -> serde_json::Value {
    let ptr_names = match resolver.ptr(IpAddr::V4(origin)) {
        Ok(v) => v,
        Err(DnsError::NotFound) => Vec::new(),
        Err(_) => Vec::new(),
    };
    let ptr = ptr_names.first().cloned();

    let (a_records, a_lookup_ok) = match helo.filter(|h| !h.is_empty()) {
        Some(h) => match resolver.a(h) {
            Ok(v) => (v, true),
            Err(DnsError::NotFound) => (Vec::new(), true),
            Err(_) => (Vec::new(), false),
        },
        None => (Vec::new(), false),
    };

    let ptr_matches_helo = match (ptr.as_deref(), helo) {
        (Some(p), Some(h)) if !h.is_empty() => eq_host(p, h),
        _ => false,
    };
    let a_matches_origin = a_lookup_ok && a_records.iter().any(|a| *a == origin);
    let aligned = ptr_matches_helo && a_matches_origin;

    serde_json::json!({
        "ok": true,
        "originIpv4": origin.to_string(),
        "ptr": ptr,
        "helo": helo.filter(|h| !h.is_empty()),
        "hostname": helo.filter(|h| !h.is_empty()),
        "aRecords": a_records.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
        "ptrMatchesHelo": ptr_matches_helo,
        "aMatchesOrigin": a_matches_origin,
        "aligned": aligned,
    })
}

/// GET|POST `/cli/mail/ptr` — show alignment (no OVH).
pub fn handle_ptr_show(_params: &HashMap<String, String>) -> CliResponse {
    let env = RealPreflightEnv;
    let resolver = match SystemResolver::public().or_else(|_| SystemResolver::new()) {
        Ok(r) => r,
        Err(e) => {
            return err_json(
                "502 Bad Gateway",
                "dns",
                format!("DNS resolver unavailable: {e}"),
            )
        }
    };
    handle_ptr_show_with(&env, &resolver, &relay_hosts())
}

pub(crate) fn handle_ptr_show_with(
    env: &dyn PreflightEnv,
    resolver: &dyn DnsResolver,
    relay_hosts: &[String],
) -> CliResponse {
    let relays = RelaySet::resolve(relay_hosts, resolver);
    let origin = match origin_ipv4(env, &relays) {
        Ok(ip) => ip,
        Err(r) => return r,
    };
    let helo = mail_hostname();
    let mut body = ptr_show_json(origin, helo.as_deref(), resolver);
    if !relays.unresolved.is_empty() {
        body["relayCheck"] = serde_json::json!({ "unresolved": relays.unresolved });
    }
    CliResponse::ok_json(body.to_string())
}

/// POST `/cli/mail/ptr` is also show (dual method, like a read that
/// agents may POST). Body ignored.
pub fn handle_ptr_show_post(_body: &[u8]) -> CliResponse {
    handle_ptr_show(&HashMap::new())
}

/// Injectable seams for set (tests never dial Stalwart or CP).
pub(crate) trait PtrSetDeps: Send {
    fn set_helo(&mut self, hostname: &str) -> Result<(), String>;
    fn persist_hostname(&mut self, hostname: &str) -> Result<(), String>;
    /// Make the running server use the new name → how it loaded (`action` |
    /// `restart`). `Err` = it keeps the old name until its next restart.
    fn reload_settings(&mut self) -> Result<&'static str, String>;
    /// The name is now the primary mail host: its newest certificate takes
    /// the default, if it has one.
    fn check_default_certificate(&mut self, hostname: &str) -> crate::domains::store::DefaultRepair;
    fn call_cp(&mut self, hostname: &str) -> Result<DnsHttpResponse, String>;
}

struct LivePtrSetDeps;

impl PtrSetDeps for LivePtrSetDeps {
    fn set_helo(&mut self, hostname: &str) -> Result<(), String> {
        let (engine, _) = crate::mail::domains::engine_from_db()?;
        engine.set_server_hostname(hostname)
    }

    fn persist_hostname(&mut self, hostname: &str) -> Result<(), String> {
        persist_hostname(hostname)
    }

    fn reload_settings(&mut self) -> Result<&'static str, String> {
        let (engine, _) = crate::mail::domains::engine_from_db()?;
        match engine.action_reload_settings() {
            Ok(()) => Ok("action"),
            Err(refused) => crate::mail::supervisor::restart_stalwart_to_reload_tls()
                .map(|()| "restart")
                .map_err(|restart| format!("ReloadSettings refused ({refused}) and {restart}")),
        }
    }

    fn check_default_certificate(&mut self, hostname: &str) -> crate::domains::store::DefaultRepair {
        match crate::mail::domains::engine_from_db() {
            Ok((client, _)) => crate::domains::store::repair_default_live(hostname, client),
            Err(e) => crate::domains::store::DefaultRepair::LeftAlone {
                primary: hostname.to_string(),
                why: format!("could not reach the mail server to check the default certificate: {e}"),
            },
        }
    }

    fn call_cp(&mut self, hostname: &str) -> Result<DnsHttpResponse, String> {
        let body = serde_json::json!({
            "hostname": hostname,
            "helo": hostname,
        })
        .to_string();
        proxy::proxy_request(
            "POST",
            "/api/dns/ptr",
            Some("k2-hostmail-ptr"),
            Some(&body),
        )
    }
}

/// Merge the local alignment snapshot `show` into k2.dev's 200 body `v`.
///
/// k2.dev asks the authoritative reverse nameservers after the write and
/// returns `published`, `authoritativePtr` and the public resolver answers.
/// When `authoritativePtr` is there it decides `ptr` / `ptrMatchesHelo` /
/// `aligned`: one recursive lookup from this box can still hold the old
/// name in cache. That lookup stays as `ptrLocal`, with `resolverNote` when
/// it differs. An older k2.dev (no `authoritativePtr`) keeps the old
/// behaviour: the local lookup decides.
fn merge_set_alignment(v: &mut serde_json::Value, show: &serde_json::Value, hostname: &str) {
    if v.get("ok").is_none() {
        v["ok"] = serde_json::json!(true);
    }
    v["hostname"] = serde_json::json!(hostname);
    v["helo"] = serde_json::json!(hostname);
    v["originIpv4"] = show["originIpv4"].clone();
    v["aRecords"] = show["aRecords"].clone();
    v["aMatchesOrigin"] = show["aMatchesOrigin"].clone();

    let authoritative = v
        .get("authoritativePtr")
        .and_then(|p| p.as_str())
        .map(|p| p.trim().trim_end_matches('.').to_string())
        .filter(|p| !p.is_empty());
    let Some(auth) = authoritative else {
        v["ptr"] = show["ptr"].clone();
        v["ptrMatchesHelo"] = show["ptrMatchesHelo"].clone();
        v["aligned"] = show["aligned"].clone();
        return;
    };

    let ptr_matches_helo = eq_host(&auth, hostname);
    let a_matches_origin = show["aMatchesOrigin"].as_bool() == Some(true);
    let local = show["ptr"].as_str().map(|s| s.to_string());
    v["ptr"] = serde_json::json!(auth);
    v["ptrSource"] = serde_json::json!("authoritative");
    v["ptrLocal"] = serde_json::json!(local);
    v["ptrMatchesHelo"] = serde_json::json!(ptr_matches_helo);
    v["aligned"] = serde_json::json!(ptr_matches_helo && a_matches_origin);
    let local_differs = match local.as_deref() {
        Some(l) => !eq_host(l, &auth),
        None => true,
    };
    if local_differs {
        v["resolverNote"] = serde_json::json!(format!(
            "this box's resolver still has {} cached; the published PTR is {auth}. \
             The cache clears within its TTL.",
            local.as_deref().unwrap_or("no PTR")
        ));
    }
}

/// POST `/cli/mail/ptr/set` `{hostname}`.
pub fn handle_ptr_set(body: &[u8]) -> CliResponse {
    // Email Notifications (security review L4): the PTR/HELO name decides
    // how K2's own mail lands; with a hosted sender it's the owner's.
    if let Err(resp) = crate::email_notify::fence::server_gate("set the mail server's PTR/HELO name") {
        return resp;
    }
    let env = RealPreflightEnv;
    let resolver = match SystemResolver::public().or_else(|_| SystemResolver::new()) {
        Ok(r) => r,
        Err(e) => {
            return err_json(
                "502 Bad Gateway",
                "dns",
                format!("DNS resolver unavailable: {e}"),
            )
        }
    };
    let mut deps = LivePtrSetDeps;
    handle_ptr_set_with(body, &env, &resolver, &relay_hosts(), &mut deps)
}

pub(crate) fn handle_ptr_set_with(
    body: &[u8],
    env: &dyn PreflightEnv,
    resolver: &dyn DnsResolver,
    relay_hosts: &[String],
    deps: &mut dyn PtrSetDeps,
) -> CliResponse {
    let parsed: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let raw = parsed
        .get("hostname")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return err_json(
            "400 Bad Request",
            "usage",
            "missing 'hostname' — the mail hostname to set as HELO/PTR \
             (e.g. mail.acme.dev)"
                .into(),
        );
    }
    let hostname = match normalize_hostname(raw) {
        Ok(h) => h,
        Err(r) => return r,
    };

    let relays = RelaySet::resolve(relay_hosts, resolver);
    let origin = match origin_ipv4(env, &relays) {
        Ok(ip) => ip,
        Err(r) => return r,
    };
    if let Err(r) = require_relays_resolved(&relays) {
        return r;
    }

    let a_records = match resolver.a(&hostname) {
        Ok(v) => v,
        Err(DnsError::NotFound) => Vec::new(),
        Err(e) => {
            return err_json(
                "502 Bad Gateway",
                "dns",
                format!("A lookup for '{hostname}' failed: {e:?}"),
            )
        }
    };
    if !a_records.iter().any(|a| *a == origin) {
        return err_json(
            "400 Bad Request",
            "a_mismatch",
            format!(
                "public A({hostname}) does not include origin IPv4 {origin} \
                 (got [{}]) — plant the A first, then retry ptr set",
                a_records
                    .iter()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }

    if let Err(e) = deps.set_helo(&hostname) {
        return err_json(
            "502 Bad Gateway",
            "helo",
            format!("Stalwart set_server_hostname failed (CP not called): {e}"),
        );
    }
    if let Err(e) = deps.persist_hostname(&hostname) {
        return err_json(
            "502 Bad Gateway",
            "helo",
            format!("persisted HELO failed after Stalwart update (CP not called): {e}"),
        );
    }
    // Neither can stop the set: the name is already written. Both are in the
    // answer, whatever k2.dev says about the PTR.
    let settings = match deps.reload_settings() {
        Ok(loaded_by) => serde_json::json!({ "loadedBy": loaded_by }),
        Err(e) => serde_json::json!({
            "warning": format!(
                "the running mail server keeps its old name until it restarts: {e}. Restart it: \
                 sudo /usr/bin/systemctl restart stalwart. Never `{CLI_NAME} hostmail disable/enable`"
            ),
        }),
    };
    let default_certificate = deps.check_default_certificate(&hostname).to_json();

    let mut out = match deps.call_cp(&hostname) {
        Ok(resp) => {
            let mut mapped = map_ptr_cp_response(&resp);
            // On success, enrich with the alignment snapshot.
            if resp.status == 200 || resp.status == 201 {
                let show = ptr_show_json(origin, Some(&hostname), resolver);
                if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&mapped.body) {
                    merge_set_alignment(&mut v, &show, &hostname);
                    mapped.body = v.to_string();
                }
            }
            mapped
        }
        Err(e) => {
            if e.contains("no tunnel token") || e.contains("tunnel.json") {
                err_json(
                    "401 Unauthorized",
                    "unpaired",
                    format!(
                        "no tunnel token in ~/.k2/tunnel.json — sign in to your account in Settings → Network → Server handle \
                         before ptr set ({e})"
                    ),
                )
            } else {
                err_json(
                    "502 Bad Gateway",
                    "upstream",
                    format!("PTR CP proxy failed: {e}"),
                )
            }
        }
    };
    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&out.body) {
        if v.is_object() {
            v["settings"] = settings;
            v["defaultCertificate"] = default_certificate;
            out.body = v.to_string();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
    use crate::mail::dns_verify::MxHost;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct FakeEnv {
        ip: Option<String>,
    }
    impl PreflightEnv for FakeEnv {
        fn is_linux(&self) -> bool {
            true
        }
        fn port_listener(&self, _port: u16) -> Option<String> {
            None
        }
        fn public_ip(&self) -> Option<String> {
            self.ip.clone()
        }
        fn rdns(&self, _ip: &str) -> Option<String> {
            None
        }
        fn outbound_25(&self) -> Result<(), String> {
            Ok(())
        }
        fn disk_free_bytes(&self) -> Option<u64> {
            Some(50 << 30)
        }
        fn total_ram_bytes(&self) -> Option<u64> {
            Some(8 << 30)
        }
    }

    #[derive(Default)]
    struct FakeDns {
        a: HashMap<String, Vec<Ipv4Addr>>,
        ptr: HashMap<String, Vec<String>>,
        a_err: HashMap<String, DnsError>,
    }
    impl DnsResolver for FakeDns {
        fn mx(&self, _name: &str) -> Result<Vec<MxHost>, DnsError> {
            Err(DnsError::NotFound)
        }
        fn txt(&self, _name: &str) -> Result<Vec<Vec<String>>, DnsError> {
            Err(DnsError::NotFound)
        }
        fn a(&self, name: &str) -> Result<Vec<Ipv4Addr>, DnsError> {
            let key = name.trim_end_matches('.').to_ascii_lowercase();
            if let Some(e) = self.a_err.get(&key) {
                return Err(e.clone());
            }
            self.a
                .get(&key)
                .cloned()
                .ok_or(DnsError::NotFound)
        }
        fn ptr(&self, ip: IpAddr) -> Result<Vec<String>, DnsError> {
            self.ptr
                .get(&ip.to_string())
                .cloned()
                .ok_or(DnsError::NotFound)
        }
        fn srv(&self, name: &str) -> Result<Vec<crate::mail::dns_verify::SrvAnswer>, DnsError> {
            panic!("ptr never looks up SRV ({name})")
        }
    }

    struct RecordingDeps {
        helo_calls: Arc<AtomicUsize>,
        cp_calls: Arc<AtomicUsize>,
        helo_fail: bool,
        persist_fail: bool,
        cp_resp: Option<DnsHttpResponse>,
        cp_err: Option<String>,
        last_helo: Arc<Mutex<Option<String>>>,
        reload: Result<&'static str, String>,
        default_cert: crate::domains::store::DefaultRepair,
        events: Arc<Mutex<Vec<&'static str>>>,
    }
    impl PtrSetDeps for RecordingDeps {
        fn set_helo(&mut self, hostname: &str) -> Result<(), String> {
            self.helo_calls.fetch_add(1, Ordering::SeqCst);
            *self.last_helo.lock().unwrap() = Some(hostname.to_string());
            self.events.lock().unwrap().push("helo");
            if self.helo_fail {
                return Err("stalwart down".into());
            }
            Ok(())
        }
        fn persist_hostname(&mut self, _hostname: &str) -> Result<(), String> {
            self.events.lock().unwrap().push("persist");
            if self.persist_fail {
                return Err("db locked".into());
            }
            Ok(())
        }
        fn reload_settings(&mut self) -> Result<&'static str, String> {
            self.events.lock().unwrap().push("reload");
            self.reload.clone()
        }
        fn check_default_certificate(&mut self, _hostname: &str) -> crate::domains::store::DefaultRepair {
            self.events.lock().unwrap().push("default-cert");
            self.default_cert.clone()
        }
        fn call_cp(&mut self, _hostname: &str) -> Result<DnsHttpResponse, String> {
            self.events.lock().unwrap().push("cp");
            self.cp_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(e) = &self.cp_err {
                return Err(e.clone());
            }
            Ok(self.cp_resp.clone().unwrap_or(DnsHttpResponse {
                status: 200,
                body: r#"{"ok":true}"#.into(),
            }))
        }
    }

    /// The relay guard as a box would build it: `relay.k2.dev` plus the
    /// old baked relays (D11 with no list stored or served).
    fn relays() -> Vec<String> {
        k2_core::tunnel::relay_list::guard_hosts(&k2_core::tunnel::config::TunnelConfig {
            server_addr: k2_core::tunnel::config::DEFAULT_SERVER_HOST.to_string(),
            ..Default::default()
        })
        .into_iter()
        .map(|r| r.host)
        .collect()
    }

    /// A resolver that answers `relay.k2.dev` (the current primary).
    fn dns_with_relay() -> FakeDns {
        let mut dns = FakeDns::default();
        dns.a
            .insert(k2_core::tunnel::config::DEFAULT_SERVER_HOST.into(), vec!["147.135.65.8".parse().unwrap()]);
        dns
    }

    fn deps_ok() -> RecordingDeps {
        RecordingDeps {
            helo_calls: Arc::new(AtomicUsize::new(0)),
            cp_calls: Arc::new(AtomicUsize::new(0)),
            helo_fail: false,
            persist_fail: false,
            cp_resp: None,
            cp_err: None,
            last_helo: Arc::new(Mutex::new(None)),
            reload: Ok("action"),
            default_cert: crate::domains::store::DefaultRepair::AlreadyRight { id: "c1".into() },
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn set_new_host(deps: &mut RecordingDeps) -> (CliResponse, serde_json::Value) {
        let env = FakeEnv { ip: Some("203.0.113.7".into()) };
        let mut dns = dns_with_relay();
        dns.a.insert("mail.new.dev".into(), vec!["203.0.113.7".parse().unwrap()]);
        let r = handle_ptr_set_with(br#"{"hostname":"mail.new.dev"}"#, &env, &dns, &relays(), deps);
        let v = serde_json::from_str(&r.body).expect("json");
        (r, v)
    }

    /// The running server only uses the new name after a settings reload, and
    /// the default certificate follows the new primary, both before k2.dev is
    /// asked to point the PTR at that name.
    #[test]
    fn set_reloads_settings_and_moves_the_default_before_the_ptr() {
        let mut deps = deps_ok();
        deps.default_cert = crate::domains::store::DefaultRepair::Repointed {
            primary: "mail.new.dev".into(),
            from: Some("old-1".into()),
            to: "new-1".into(),
            loaded_by: "action",
            note: None,
        };
        let (r, v) = set_new_host(&mut deps);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(*deps.events.lock().unwrap(), vec!["helo", "persist", "reload", "default-cert", "cp"]);
        assert_eq!(v["settings"]["loadedBy"], "action", "{v}");
        assert_eq!(v["defaultCertificate"]["state"], "moved", "{v}");
        assert_eq!(v["defaultCertificate"]["from"], "old-1", "{v}");
        assert_eq!(v["defaultCertificate"]["certificateId"], "new-1", "{v}");
    }

    /// No certificate for the new name yet: the set still works and says so.
    #[test]
    fn set_with_no_certificate_for_the_name_succeeds_and_says_so() {
        let mut deps = deps_ok();
        deps.default_cert = crate::domains::store::DefaultRepair::LeftAlone {
            primary: "mail.new.dev".into(),
            why: crate::domains::store::no_live_primary_warning("mail.new.dev", Some("old-1")),
        };
        let (r, v) = set_new_host(&mut deps);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(v["defaultCertificate"]["state"], "left-alone", "{v}");
        let w = v["defaultCertificate"]["warning"].as_str().expect("warning");
        assert!(w.contains(&format!("{CLI_NAME} cert issue mail.new.dev")) && w.contains("stays old-1"), "{w}");
    }

    /// A refused reload doesn't undo the set: the answer says what to do.
    #[test]
    fn set_with_a_refused_reload_warns_and_still_asks_for_the_ptr() {
        let mut deps = deps_ok();
        deps.reload = Err("ReloadSettings refused (validationFailed) and no door".into());
        let (r, v) = set_new_host(&mut deps);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let w = v["settings"]["warning"].as_str().expect("warning");
        assert!(w.contains("validationFailed") && w.contains("systemctl restart stalwart"), "{w}");
        assert!(v["settings"].get("loadedBy").is_none(), "{v}");
        assert_eq!(deps.cp_calls.load(Ordering::SeqCst), 1);
    }

    /// k2.dev failing still answers for what already changed here.
    #[test]
    fn a_failed_ptr_call_still_reports_the_reload_and_the_default() {
        let mut deps = deps_ok();
        deps.cp_err = Some("no tunnel token in ~/.k2/tunnel.json".into());
        let (r, v) = set_new_host(&mut deps);
        assert_eq!(r.status, "401 Unauthorized", "{}", r.body);
        assert_eq!(v["settings"]["loadedBy"], "action", "{v}");
        assert_eq!(v["defaultCertificate"]["state"], "already-right", "{v}");
    }

    /// Refused before anything was written: no reload, no default check.
    #[test]
    fn a_refused_set_neither_reloads_nor_touches_the_default() {
        let mut deps = deps_ok();
        let env = FakeEnv { ip: Some("203.0.113.7".into()) };
        let r = handle_ptr_set_with(br#"{"hostname":"mail.new.dev"}"#, &env, &dns_with_relay(), &relays(), &mut deps);
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        assert!(deps.events.lock().unwrap().is_empty());

        let mut deps = deps_ok();
        deps.helo_fail = true;
        let (r, _) = set_new_host(&mut deps);
        assert_eq!(r.status, "502 Bad Gateway", "{}", r.body);
        assert_eq!(*deps.events.lock().unwrap(), vec!["helo"]);
    }

    #[test]
    fn map_ptr_cp_preserves_501_ptr_provider() {
        let resp = DnsHttpResponse {
            status: 501,
            body: r#"{"ok":false,"error":{"code":"ptr_provider","provider":"hcloud","hint":"Hetzner later"}}"#.into(),
        };
        let r = map_ptr_cp_response(&resp);
        assert_eq!(r.status, "501 Not Implemented", "{}", r.body);
        assert!(r.body.contains("ptr_provider"), "{}", r.body);
        assert!(r.body.contains("hcloud"), "{}", r.body);
        assert!(!r.status.starts_with("502"), "must not collapse 501→502");
    }

    #[test]
    fn map_ptr_cp_preserves_403_tunnel_only() {
        let resp = DnsHttpResponse {
            status: 403,
            body: r#"{"ok":false,"error":{"code":"tunnel_only","hint":"cookie on bind is 403"}}"#
                .into(),
        };
        let r = map_ptr_cp_response(&resp);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains("tunnel_only"), "{}", r.body);
    }

    #[test]
    fn show_alignment_flags() {
        let mut dns = FakeDns::default();
        let origin: Ipv4Addr = "203.0.113.7".parse().unwrap();
        dns.ptr
            .insert("203.0.113.7".into(), vec!["mail.acme.dev".into()]);
        dns.a
            .insert("mail.acme.dev".into(), vec![origin]);
        let v = ptr_show_json(origin, Some("mail.acme.dev"), &dns);
        assert_eq!(v["originIpv4"], "203.0.113.7");
        assert_eq!(v["ptr"], "mail.acme.dev");
        assert_eq!(v["helo"], "mail.acme.dev");
        assert_eq!(v["ptrMatchesHelo"], true);
        assert_eq!(v["aMatchesOrigin"], true);
        assert_eq!(v["aligned"], true);
    }

    #[test]
    fn show_misaligned_when_ptr_differs() {
        let mut dns = FakeDns::default();
        let origin: Ipv4Addr = "203.0.113.7".parse().unwrap();
        dns.ptr.insert(
            "203.0.113.7".into(),
            vec!["ns1003061.ip-40-160-53.us".into()],
        );
        dns.a
            .insert("mail.acme.dev".into(), vec![origin]);
        let v = ptr_show_json(origin, Some("mail.acme.dev"), &dns);
        assert_eq!(v["ptrMatchesHelo"], false);
        assert_eq!(v["aMatchesOrigin"], true);
        assert_eq!(v["aligned"], false);
    }

    #[test]
    fn set_a_mismatch_is_400_and_skips_helo_and_cp() {
        let env = FakeEnv {
            ip: Some("203.0.113.7".into()),
        };
        let mut dns = dns_with_relay();
        dns.a.insert(
            "mail.acme.dev".into(),
            vec!["198.51.100.9".parse().unwrap()],
        );
        let mut deps = deps_ok();
        let helo_n = Arc::clone(&deps.helo_calls);
        let cp_n = Arc::clone(&deps.cp_calls);
        let r = handle_ptr_set_with(
            br#"{"hostname":"mail.acme.dev"}"#,
            &env,
            &dns,
            &relays(),
            &mut deps,
        );
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        assert!(r.body.contains("a_mismatch"), "{}", r.body);
        assert_eq!(helo_n.load(Ordering::SeqCst), 0, "must not set HELO");
        assert_eq!(cp_n.load(Ordering::SeqCst), 0, "must not call CP");
    }

    #[test]
    fn set_helo_fail_skips_cp() {
        let env = FakeEnv {
            ip: Some("203.0.113.7".into()),
        };
        let mut dns = dns_with_relay();
        dns.a.insert(
            "mail.acme.dev".into(),
            vec!["203.0.113.7".parse().unwrap()],
        );
        let mut deps = deps_ok();
        deps.helo_fail = true;
        let cp_n = Arc::clone(&deps.cp_calls);
        let r = handle_ptr_set_with(
            br#"{"hostname":"mail.acme.dev"}"#,
            &env,
            &dns,
            &relays(),
            &mut deps,
        );
        assert_eq!(r.status, "502 Bad Gateway", "{}", r.body);
        assert!(r.body.contains("helo"), "{}", r.body);
        assert!(r.body.contains("CP not called"), "{}", r.body);
        assert_eq!(cp_n.load(Ordering::SeqCst), 0, "must not call CP after HELO fail");
    }

    #[test]
    fn set_unpaired_is_loud() {
        let env = FakeEnv {
            ip: Some("203.0.113.7".into()),
        };
        let mut dns = dns_with_relay();
        dns.a.insert(
            "mail.acme.dev".into(),
            vec!["203.0.113.7".parse().unwrap()],
        );
        let mut deps = deps_ok();
        deps.cp_err = Some("no tunnel token in ~/.k2/tunnel.json — pair K2 Connect first".into());
        let r = handle_ptr_set_with(
            br#"{"hostname":"mail.acme.dev"}"#,
            &env,
            &dns,
            &relays(),
            &mut deps,
        );
        assert_eq!(r.status, "401 Unauthorized", "{}", r.body);
        assert!(r.body.contains("unpaired") || r.body.contains("tunnel"), "{}", r.body);
    }

    #[test]
    fn set_success_calls_helo_then_cp() {
        let env = FakeEnv {
            ip: Some("203.0.113.7".into()),
        };
        let mut dns = dns_with_relay();
        let origin: Ipv4Addr = "203.0.113.7".parse().unwrap();
        dns.a
            .insert("mail.acme.dev".into(), vec![origin]);
        dns.ptr
            .insert("203.0.113.7".into(), vec!["mail.acme.dev".into()]);
        let mut deps = deps_ok();
        let helo_n = Arc::clone(&deps.helo_calls);
        let cp_n = Arc::clone(&deps.cp_calls);
        let last = Arc::clone(&deps.last_helo);
        let r = handle_ptr_set_with(
            br#"{"hostname":"Mail.Acme.Dev."}"#,
            &env,
            &dns,
            &relays(),
            &mut deps,
        );
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(helo_n.load(Ordering::SeqCst), 1);
        assert_eq!(cp_n.load(Ordering::SeqCst), 1);
        assert_eq!(last.lock().unwrap().as_deref(), Some("mail.acme.dev"));
    }

    /// A set whose A matches origin, local resolver answers `local_ptr`,
    /// and k2.dev answers `cp_body` with 200.
    fn set_with_cp_body(local_ptr: Option<&str>, cp_body: &str) -> serde_json::Value {
        let env = FakeEnv {
            ip: Some("203.0.113.7".into()),
        };
        let mut dns = dns_with_relay();
        let origin: Ipv4Addr = "203.0.113.7".parse().unwrap();
        dns.a.insert("mail.acme.dev".into(), vec![origin]);
        if let Some(p) = local_ptr {
            dns.ptr.insert("203.0.113.7".into(), vec![p.into()]);
        }
        let mut deps = deps_ok();
        deps.cp_resp = Some(DnsHttpResponse {
            status: 200,
            body: cp_body.into(),
        });
        let r = handle_ptr_set_with(
            br#"{"hostname":"mail.acme.dev"}"#,
            &env,
            &dns,
            &relays(),
            &mut deps,
        );
        assert_eq!(r.status, "200 OK", "{}", r.body);
        serde_json::from_str(&r.body).expect("set body is JSON")
    }

    const STOCK: &str = "ns1003061.ip-40-160-53.us";

    #[test]
    fn set_authoritative_match_with_stale_local_is_aligned_with_cache_note() {
        let v = set_with_cp_body(
            Some(STOCK),
            r#"{"ok":true,"ipv4":"203.0.113.7","hostname":"mail.acme.dev","reverse":"mail.acme.dev","changed":true,"published":true,"authoritativePtr":"mail.acme.dev","resolvers":[{"server":"dns100.ovh.us","ptr":"mail.acme.dev"},{"server":"8.8.8.8","ptr":"ns1003061.ip-40-160-53.us"},{"server":"1.1.1.1","ptr":"mail.acme.dev"}],"hint":"Authoritative reverse is mail.acme.dev. 8.8.8.8 still has ns1003061.ip-40-160-53.us cached."}"#,
        );
        assert_eq!(v["aligned"], true, "{v}");
        assert_eq!(v["ptr"], "mail.acme.dev", "{v}");
        assert_eq!(v["ptrSource"], "authoritative", "{v}");
        assert_eq!(v["ptrLocal"], STOCK, "{v}");
        assert_eq!(v["ptrMatchesHelo"], true, "{v}");
        assert_eq!(v["aMatchesOrigin"], true, "{v}");
        assert_eq!(v["published"], true, "{v}");
        let note = v["resolverNote"].as_str().expect("resolverNote present");
        assert!(note.contains(STOCK), "{note}");
        assert!(note.contains("TTL"), "{note}");
        // k2.dev's own fields pass through.
        assert_eq!(v["resolvers"].as_array().expect("resolvers").len(), 3, "{v}");
        assert!(v["hint"].as_str().expect("hint").contains("8.8.8.8"), "{v}");
    }

    #[test]
    fn set_authoritative_match_with_fresh_local_has_no_cache_note() {
        let v = set_with_cp_body(
            Some("mail.acme.dev."),
            r#"{"ok":true,"published":true,"authoritativePtr":"mail.acme.dev"}"#,
        );
        assert_eq!(v["aligned"], true, "{v}");
        assert_eq!(v["ptrLocal"], "mail.acme.dev.", "{v}");
        assert!(v.get("resolverNote").is_none(), "{v}");
    }

    #[test]
    fn set_authoritative_mismatch_is_not_aligned_even_if_local_matches() {
        let v = set_with_cp_body(
            Some("mail.acme.dev"),
            r#"{"ok":true,"published":false,"authoritativePtr":"ns1003061.ip-40-160-53.us"}"#,
        );
        assert_eq!(v["aligned"], false, "{v}");
        assert_eq!(v["ptrMatchesHelo"], false, "{v}");
        assert_eq!(v["ptr"], STOCK, "{v}");
        assert_eq!(v["ptrLocal"], "mail.acme.dev", "{v}");
    }

    #[test]
    fn set_without_authoritative_ptr_keeps_local_lookup_behaviour() {
        // Older k2.dev: plain {"ok":true}. Local stale PTR decides.
        let old = set_with_cp_body(Some(STOCK), r#"{"ok":true}"#);
        assert_eq!(old["aligned"], false, "{old}");
        assert_eq!(old["ptr"], STOCK, "{old}");
        assert_eq!(old["ptrMatchesHelo"], false, "{old}");
        assert!(old.get("ptrLocal").is_none(), "{old}");
        assert!(old.get("ptrSource").is_none(), "{old}");
        assert!(old.get("resolverNote").is_none(), "{old}");

        // published:null (auth NS unreachable) sends authoritativePtr null.
        let unknown = set_with_cp_body(
            Some("mail.acme.dev"),
            r#"{"ok":true,"published":null,"authoritativePtr":null}"#,
        );
        assert_eq!(unknown["aligned"], true, "{unknown}");
        assert_eq!(unknown["ptr"], "mail.acme.dev", "{unknown}");
        assert!(unknown.get("ptrSource").is_none(), "{unknown}");
    }

    #[test]
    fn map_ptr_cp_html_404_names_what_we_know() {
        let resp = DnsHttpResponse {
            status: 404,
            body: "<!DOCTYPE html><html><body>404: This page could not be found.</body></html>"
                .into(),
        };
        let r = map_ptr_cp_response(&resp);
        assert_eq!(r.status, "404 Not Found", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], "not_found", "{}", r.body);
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("404 (not JSON)"), "{hint}");
        assert!(hint.contains("PTR route may be missing"), "{hint}");
        assert!(hint.contains("no K2X servers row"), "{hint}");
        assert!(!hint.contains("PTR write refused"), "{hint}");
    }

    #[test]
    fn map_ptr_cp_json_404_route_missing_passes_through() {
        let body = r#"{"ok":false,"error":{"code":"route_missing","hint":"POST /api/dns/ptr is not a deployed DNS route."}}"#;
        let resp = DnsHttpResponse {
            status: 404,
            body: body.into(),
        };
        let r = map_ptr_cp_response(&resp);
        assert_eq!(r.status, "404 Not Found", "{}", r.body);
        assert_eq!(r.body, body);
    }

    #[test]
    fn set_missing_hostname_is_usage() {
        let env = FakeEnv {
            ip: Some("203.0.113.7".into()),
        };
        let dns = FakeDns::default();
        let mut deps = deps_ok();
        let r = handle_ptr_set_with(br#"{}"#, &env, &dns, &relays(), &mut deps);
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        assert!(r.body.contains("hostname"), "{}", r.body);
    }

    /// One set + one show for `origin` against `hosts`: (set response,
    /// show response, Stalwart calls, k2.dev calls).
    fn set_and_show(
        origin: &str,
        dns: &FakeDns,
        hosts: &[String],
    ) -> (CliResponse, CliResponse, usize, usize) {
        // A show that gets past the guard reads the singleton mail_server row.
        let _mail = crate::mail::mail_server_test_lock();
        let env = FakeEnv {
            ip: Some(origin.into()),
        };
        let mut deps = deps_ok();
        let helo_n = Arc::clone(&deps.helo_calls);
        let cp_n = Arc::clone(&deps.cp_calls);
        let set = handle_ptr_set_with(br#"{"hostname":"mail.acme.dev"}"#, &env, dns, hosts, &mut deps);
        let show = handle_ptr_show_with(&env, dns, hosts);
        (set, show, helo_n.load(Ordering::SeqCst), cp_n.load(Ordering::SeqCst))
    }

    fn assert_refused_as_relay(origin: &str, relay: &str, dns: &FakeDns, hosts: &[String]) {
        let (set, show, helo, cp) = set_and_show(origin, dns, hosts);
        for r in [&set, &show] {
            assert_eq!(r.status, "502 Bad Gateway", "{}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["error"]["code"], "origin_ip", "{}", r.body);
            let hint = v["error"]["hint"].as_str().expect("hint");
            assert!(hint.contains(origin), "{hint}");
            assert!(hint.contains(&format!("is a {PRODUCT_NAME} relay ({relay})")), "{hint}");
            assert!(hint.contains("never a relay"), "{hint}");
        }
        assert_eq!(helo, 0, "Stalwart must not be called");
        assert_eq!(cp, 0, "k2.dev must not be called");
    }

    /// PRD test 21 (was `refuse_connect_vip_as_origin`): the old baked
    /// relay is refused through the injected host set, not a constant.
    #[test]
    fn refuse_an_old_baked_relay_as_origin() {
        let mut dns = dns_with_relay();
        dns.a.insert("mail.acme.dev".into(), vec!["178.156.232.105".parse().unwrap()]);
        assert_refused_as_relay("178.156.232.105", "178.156.232.105", &dns, &relays());
        assert_refused_as_relay("40.160.53.25", "40.160.53.25", &dns, &relays());
    }

    /// PRD test 16: the origin is an IP literal in the stored list (a
    /// provisioned or hand-written relay) → refused, nothing called.
    #[test]
    fn refuse_a_stored_relay_ip_as_origin() {
        let hosts: Vec<String> =
            k2_core::tunnel::relay_list::guard_hosts(&k2_core::tunnel::config::TunnelConfig {
                server_addr: "203.0.113.50".to_string(),
                relays: vec![
                    k2_core::tunnel::RelayEndpoint { host: "203.0.113.50".into(), port: 7000 },
                    k2_core::tunnel::RelayEndpoint { host: "198.51.100.60".into(), port: 7000 },
                ],
                ..Default::default()
            })
            .into_iter()
            .map(|r| r.host)
            .collect();
        let mut dns = dns_with_relay();
        dns.a.insert("mail.acme.dev".into(), vec!["198.51.100.60".parse().unwrap()]);
        assert_refused_as_relay("198.51.100.60", "198.51.100.60", &dns, &hosts);
    }

    /// PRD test 17: the origin is what `relay.k2.dev` resolves to, while
    /// the stored list names something else → refused.
    #[test]
    fn refuse_the_relay_names_address_as_origin() {
        let hosts: Vec<String> = vec!["203.0.113.50".into(), k2_core::tunnel::config::DEFAULT_SERVER_HOST.into()];
        let mut dns = dns_with_relay();
        dns.a.insert("mail.acme.dev".into(), vec!["147.135.65.8".parse().unwrap()]);
        assert_refused_as_relay("147.135.65.8", k2_core::tunnel::config::DEFAULT_SERVER_HOST, &dns, &hosts);
    }

    /// PRD test 18: the relay k2.dev served as `active` (any served relay
    /// lands in the guard set; `guard_hosts` itself is tested in k2-core)
    /// → refused, by name too.
    #[test]
    fn refuse_the_served_active_relay_as_origin() {
        let hosts: Vec<String> = vec![
            k2_core::tunnel::config::DEFAULT_SERVER_HOST.into(),
            "pool-14.relays.example".into(),
        ];
        let mut dns = dns_with_relay();
        dns.a
            .insert("pool-14.relays.example".into(), vec!["192.0.2.14".parse().unwrap()]);
        dns.a.insert("mail.acme.dev".into(), vec!["192.0.2.14".parse().unwrap()]);
        assert_refused_as_relay("192.0.2.14", "pool-14.relays.example", &dns, &hosts);
    }

    /// PRD test 19: an unrelated origin proceeds exactly as before (the
    /// success tests above run with the full guard too).
    #[test]
    fn an_unrelated_origin_passes_the_relay_guard() {
        let mut dns = dns_with_relay();
        dns.a.insert("mail.acme.dev".into(), vec!["203.0.113.7".parse().unwrap()]);
        let (set, show, helo, cp) = set_and_show("203.0.113.7", &dns, &relays());
        assert_eq!(set.status, "200 OK", "{}", set.body);
        assert_eq!(show.status, "200 OK", "{}", show.body);
        let v: serde_json::Value = serde_json::from_str(&show.body).expect("json");
        assert!(v.get("relayCheck").is_none(), "{v}");
        assert_eq!((helo, cp), (1, 1));
    }

    /// PRD test 20 (D14): `relay.k2.dev` won't resolve → `set` refuses
    /// with `relay_check` and calls nothing; `show` answers and notes it.
    #[test]
    fn an_unresolvable_relay_name_blocks_set_and_is_noted_by_show() {
        for dns in [
            {
                let mut d = FakeDns::default();
                d.a.insert("mail.acme.dev".into(), vec!["203.0.113.7".parse().unwrap()]);
                d
            },
            {
                let mut d = FakeDns::default();
                d.a.insert("mail.acme.dev".into(), vec!["203.0.113.7".parse().unwrap()]);
                d.a_err.insert(k2_core::tunnel::config::DEFAULT_SERVER_HOST.into(), DnsError::Other("timeout".into()));
                d
            },
        ] {
            let (set, show, helo, cp) = set_and_show("203.0.113.7", &dns, &relays());
            assert_eq!(set.status, "502 Bad Gateway", "{}", set.body);
            let v: serde_json::Value = serde_json::from_str(&set.body).expect("json");
            assert_eq!(v["error"]["code"], "relay_check", "{}", set.body);
            let hint = v["error"]["hint"].as_str().expect("hint");
            assert!(hint.contains(&format!("could not resolve relay name {}; retry", k2_core::tunnel::config::DEFAULT_SERVER_HOST)), "{hint}");
            assert_eq!((helo, cp), (0, 0), "Stalwart and k2.dev must not be called");
            assert_eq!(show.status, "200 OK", "{}", show.body);
            let v: serde_json::Value = serde_json::from_str(&show.body).expect("json");
            assert_eq!(v["relayCheck"]["unresolved"], serde_json::json!([k2_core::tunnel::config::DEFAULT_SERVER_HOST]), "{v}");
        }
    }

    /// PRD test 21: no relay address is baked into the guard's code.
    #[test]
    fn ratchet_no_relay_ip_in_the_ptr_guard_code() {
        let src = include_str!("ptr.rs");
        let code = src.split("\n#[cfg(test)]\nmod tests").next().expect("code part");
        for ip in ["178.156.232.105", "40.160.53.25", "147.135.65.8"] {
            assert!(!code.contains(ip), "ptr.rs code must not bake relay IP {ip}");
        }
        assert!(!code.contains("Ipv4Addr::new("), "no IPv4 literal constants in the guard");
    }

    #[test]
    fn get_set_path_is_method_not_allowed_in_dispatch() {
        // Pin the house rule: GET /cli/mail/ptr/set must 405 via the
        // mail_routes GET chain (wired in mail_routes::dispatch).
        let r = crate::mail_routes::dispatch(
            "/cli/mail/ptr/set",
            &HashMap::new(),
        )
        .expect("claimed");
        assert_eq!(r.status, "405 Method Not Allowed", "{}", r.body);
    }
}
