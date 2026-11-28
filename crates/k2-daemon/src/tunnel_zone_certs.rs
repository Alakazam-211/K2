//! The E2E listener's certificates for zones other than k2.dev
//! (multi-zone A3): the set it serves from, and which one a name gets.
//!
//! - **Switch off or shadow, or no names list:** nothing here is used. The
//!   listener serves its k2.dev certificate exactly as before.
//! - **Switch on, with a list:** a name the door lets in
//!   ([`crate::tunnel_tls_names`]) gets the certificate of the zone it is
//!   in: the k2.dev certificate for the k2.dev name, else that zone's own
//!   certificate, and only when that certificate names it. A zone with no
//!   certificate here yet is dark (the handshake fails), never served with
//!   another zone's certificate.
//!
//! The chains come from [`k2_core::tunnel::zone_certs`], which checks each
//! one against the box key before it is installed or served. The private
//! key is the box key on disk; nothing here logs it.
//!
//! Owner routes (owner token only, the switch arm in the dispatcher):
//! - `POST /cli/tunnel/zone-cert/csr` `{zone}`: the CSR for that zone,
//!   from the box key. 200 `{zone, names, csr}`.
//! - `POST /cli/tunnel/zone-cert/import` `{zone, chain}`: check and install
//!   a signed chain for that zone, and serve it at once. 200 `{zone, names,
//!   notAfter}`.
//!
//! A refusal by the box's state (switch off, no list, a zone that is not
//! this box's, the k2.dev zone) is 409; a chain that fails a check is 400.
//! Both carry `{ok:false, error:{code, hint}}`.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use k2_core::tunnel::names::{self, Mode, Names};
use k2_core::tunnel::zone_certs::{self, Checked, ZoneCertError, ZoneTarget};
use rustls::sign::CertifiedKey;

use crate::cli::CliResponse;

/// The export route.
pub const CSR_ROUTE: &str = "/cli/tunnel/zone-cert/csr";
/// The import route.
pub const IMPORT_ROUTE: &str = "/cli/tunnel/zone-cert/import";

/// Most bytes the import route reads: a PEM chain of [`zone_certs::MAX_CHAIN`]
/// certificates and the JSON around it fit with room to spare. A larger body
/// is refused before it is read (413 `body_too_large`).
pub const MAX_BODY: usize = 64 * 1024;

/// The audit event for every import (`auth-audit.jsonl`: Settings, Logs,
/// Access Audit, and `k2 users audit`), with who sent it and how.
pub const AUDIT_EVENT: &str = "tunnel.zone-cert.import";

/// One zone's certificate as served.
#[derive(Debug, Clone)]
struct Served {
    /// The box's name in the zone the certificate was checked for.
    primary: String,
    /// The leaf's names.
    names: Vec<String>,
    key: Arc<CertifiedKey>,
}

static SERVED: RwLock<BTreeMap<String, Served>> = RwLock::new(BTreeMap::new());

fn served_read() -> std::sync::RwLockReadGuard<'static, BTreeMap<String, Served>> {
    SERVED.read().unwrap_or_else(|p| p.into_inner())
}

fn served_write() -> std::sync::RwLockWriteGuard<'static, BTreeMap<String, Served>> {
    SERVED.write().unwrap_or_else(|p| p.into_inner())
}

/// The zones served now, sorted.
pub fn served_zones() -> Vec<String> {
    served_read().keys().cloned().collect()
}

/// Stop serving `zone`'s certificate. Returns whether one was served.
pub fn stop_serving(zone: &str) -> bool {
    served_write().remove(zone).is_some()
}

/// Serve `chain_pem` (already checked for `target`) with the box key.
fn serve(target: &ZoneTarget, chain_pem: &str, checked: &Checked, key_pem: &str) -> Result<(), String> {
    let key = crate::apps::custom_names::certified_key(chain_pem, key_pem)?;
    served_write().insert(
        target.zone.clone(),
        Served { primary: target.primary.clone(), names: checked.names.clone(), key },
    );
    Ok(())
}

/// The switch and the list, as the hot path reads them.
fn live() -> (Mode, Option<Names>) {
    (names::host_view().mode, names::current())
}

/// [`live`] after loading the stored list, as at the listener's start
/// (which can come before the first relay refresh).
fn live_synced() -> (Mode, Option<Names>) {
    if let Ok(cfg) = k2_core::tunnel::config::load() {
        zone_certs::sync_names(&cfg);
    }
    live()
}

/// Whether the listener needs its k2.dev certificate (see
/// [`zone_certs::needs_platform_cert_in`]).
pub fn needs_platform_cert() -> bool {
    let (mode, list) = live_synced();
    zone_certs::needs_platform_cert_in(mode, list.as_ref())
}

/// Serve every installed chain that still checks out for the zones the box
/// takes a certificate for now. Called when the listener starts. Returns
/// the zones served.
pub fn load_installed() -> Vec<String> {
    let (mode, list) = live_synced();
    let targets = zone_certs::targets_in(mode, list.as_ref());
    if targets.is_empty() {
        return Vec::new();
    }
    let key = match k2_core::tunnel::tls::load_or_generate_keypair() {
        Ok(k) => k,
        Err(e) => {
            k2_core::log_debug!("[daemon/e2e] zone certificates not loaded: the box key: {e}");
            return Vec::new();
        }
    };
    let mut loaded = Vec::new();
    for t in targets {
        // What was last asked and issued (a 409 may have trimmed the wildcard).
        let t = crate::tunnel_zone_renewer::issued_target(&t);
        match serve_installed(&t, &key) {
            Ok(true) => loaded.push(t.zone.clone()),
            Ok(false) => {}
            Err(e) => k2_core::log_debug!("[daemon/e2e] zone certificate for {} not served: {e}", t.zone),
        }
    }
    loaded
}

/// Serve `target`'s installed chain when it still checks out against the
/// box key now. `Ok(false)`: none that does.
pub fn serve_installed(target: &ZoneTarget, key: &rcgen::KeyPair) -> Result<bool, String> {
    match zone_certs::installed_checked(target, key) {
        Some((chain, checked)) => serve(target, &chain, &checked, &key.serialize_pem()).map(|()| true),
        None => Ok(false),
    }
}

/// `(zone, the name its certificate was checked for)` for every served zone.
pub fn served_primaries() -> Vec<(String, String)> {
    served_read().iter().map(|(z, s)| (z.clone(), s.primary.clone())).collect()
}

/// Whether `names` (a leaf's names) covers `host`: the name itself, or one
/// label under a wildcard.
fn covers(names: &[String], host: &str) -> bool {
    names.iter().any(|n| match n.strip_prefix("*.") {
        Some(base) => names::label_under(host, base).is_some_and(|l| !l.contains('.')),
        None => n == host,
    })
}

/// The certificate for `sni`, a name the door let in (lowercased, no
/// trailing dot). `tunnel` is the k2.dev certificate, when the listener
/// holds one.
pub fn cert_for(sni: &str, tunnel: Option<&Arc<CertifiedKey>>) -> Option<Arc<CertifiedKey>> {
    let (mode, list) = live();
    cert_for_in(mode, list.as_ref(), sni, tunnel)
}

/// [`cert_for`] for a given switch and list.
pub fn cert_for_in(
    mode: Mode,
    list: Option<&Names>,
    sni: &str,
    tunnel: Option<&Arc<CertifiedKey>>,
) -> Option<Arc<CertifiedKey>> {
    let Some(list) = list.filter(|_| mode == Mode::On) else {
        return tunnel.cloned();
    };
    let entry = list
        .entries
        .iter()
        .filter(|e| names::is_or_under(sni, &e.fqdn))
        .max_by_key(|e| e.fqdn.len())?;
    if zone_certs::is_legacy_cert_zone(Some(list), &entry.zone) {
        return tunnel.cloned();
    }
    let served = served_read();
    let s = served.get(&entry.zone)?;
    (s.primary == entry.fqdn && covers(&s.names, sni)).then(|| Arc::clone(&s.key))
}

/// The certificate for a hello with no SNI: the k2.dev one, else the
/// primary zone's when it is served (a partner box), else none.
pub fn default_cert(tunnel: Option<&Arc<CertifiedKey>>) -> Option<Arc<CertifiedKey>> {
    if let Some(t) = tunnel {
        return Some(Arc::clone(t));
    }
    let (mode, list) = live();
    let list = list.filter(|_| mode == Mode::On)?;
    let primary = list.primary().fqdn.clone();
    cert_for_in(Mode::On, Some(&list), &primary, None)
}

// ── Routes ─────────────────────────────────────────────────────────────

fn refusal(e: &ZoneCertError) -> CliResponse {
    CliResponse {
        status: if e.is_state() { "409 Conflict" } else { "400 Bad Request" },
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": e.code(), "hint": e.to_string() },
        })
        .to_string(),
    }
}

#[derive(serde::Deserialize)]
struct ZoneBody {
    zone: String,
    #[serde(default)]
    chain: Option<String>,
}

fn target_for(zone: &str) -> Result<ZoneTarget, CliResponse> {
    let cfg = k2_core::tunnel::config::load().map_err(|e| CliResponse::internal_error(format!("load tunnel config: {e}")))?;
    zone_certs::target(&cfg, zone).map_err(|e| refusal(&e))
}

/// The 413 for an import body over [`MAX_BODY`].
pub fn body_too_large() -> CliResponse {
    CliResponse {
        status: "413 Payload Too Large",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "body_too_large", "hint": format!("an import body is at most {MAX_BODY} bytes") },
        })
        .to_string(),
    }
}

/// Record one import in the owner's access audit: the credential (only the
/// owner token reaches this route), the way in (`loopback`, `lan`,
/// `tunnel`), the zone and what came of it. Never the chain or a key.
pub fn audit_import(ingress: &str, zone: &str, outcome: &str) {
    k2_core::auth_audit::record(
        &k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, "owner", format!("{outcome} zone={zone}"), ingress, "-", "cli")
            .with_actor("owner-token"),
    );
}

/// The code of a refusal answer, for the audit line.
fn code_of(r: &CliResponse) -> String {
    serde_json::from_str::<serde_json::Value>(&r.body)
        .ok()
        .and_then(|v| v["error"]["code"].as_str().map(str::to_string))
        .unwrap_or_else(|| r.status.to_string())
}

/// `POST /cli/tunnel/zone-cert/csr` and `/import`: run on the blocking
/// pool by the caller. `ingress` is how the owner's request came in; every
/// import is audited with it, refused or not.
pub fn handle(path: &str, body: &[u8], ingress: &str) -> CliResponse {
    let r = handle_inner(path, body);
    if path == IMPORT_ROUTE {
        let zone = serde_json::from_slice::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v["zone"].as_str().map(|z| z.chars().take(253).collect::<String>()))
            .unwrap_or_else(|| "-".into());
        let outcome = if r.status.starts_with("200") { "ok".to_string() } else { format!("refused {}", code_of(&r)) };
        audit_import(ingress, &zone, &outcome);
    }
    r
}

fn handle_inner(path: &str, body: &[u8]) -> CliResponse {
    if path == IMPORT_ROUTE && body.len() > MAX_BODY {
        return body_too_large();
    }
    let req: ZoneBody = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let target = match target_for(&req.zone) {
        Ok(t) => t,
        Err(r) => return r,
    };
    match path {
        CSR_ROUTE => match zone_certs::csr(&target) {
            Ok(csr) => CliResponse::ok_json(
                serde_json::json!({ "zone": target.zone, "names": target.names, "csr": csr }).to_string(),
            ),
            Err(e) => refusal(&e),
        },
        IMPORT_ROUTE => {
            let Some(chain) = req.chain.filter(|c| !c.trim().is_empty()) else {
                return CliResponse::bad_request("chain is required");
            };
            import_and_serve(&target, &chain)
        }
        _ => CliResponse::not_found(),
    }
}

fn import_and_serve(target: &ZoneTarget, chain: &str) -> CliResponse {
    let checked = match zone_certs::import(target, chain) {
        Ok(c) => c,
        Err(e) => return refusal(&e),
    };
    // The renewer reads what was asked from this record: all the names.
    let meta = k2_core::tunnel::zone_broker::ZoneMeta {
        names_version: names::version().unwrap_or(0),
        asked: target.names.clone(),
    };
    if let Err(e) = k2_core::tunnel::zone_broker::write_meta(&target.zone, &meta) {
        k2_core::log_debug!("[daemon/e2e] WARN meta for {} not saved: {e}", target.zone);
    }
    let key_pem = match k2_core::tunnel::tls::load_or_generate_keypair() {
        Ok(k) => k.serialize_pem(),
        Err(e) => return refusal(&ZoneCertError::Key(e)),
    };
    if let Err(e) = serve(target, chain, &checked, &key_pem) {
        return CliResponse::internal_error(format!("installed, but not served: {e}"));
    }
    CliResponse::ok_json(
        serde_json::json!({ "zone": target.zone, "names": checked.names, "notAfter": checked.not_after })
            .to_string(),
    )
}

/// Forget every served zone certificate (tests).
#[cfg(test)]
pub(crate) fn reset_for_test() {
    served_write().clear();
}

#[cfg(test)]
#[path = "tunnel_zone_certs_tests.rs"]
pub(crate) mod tests;
