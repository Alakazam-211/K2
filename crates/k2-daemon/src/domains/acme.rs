//! On-box ACME for custom-domain hostnames (C6/C17/C18).
//!
//! Proof order: DNS-01 if `dns_write`; else HTTP-01 on :80 **unless the
//! hostname is a CNAME** (LE follows it; `mail` → `mail.lumon.io:80` is
//! often closed / tls-alpn); else TLS-ALPN if this box can bind :443.
//! DNS-01 plants `_acme-challenge.<host>` TXT (a different owner name
//! than the `mail` CNAME). Never cert.k2.dev. Never silent rcgen.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use instant_acme::{
    Account, ChallengeType, Identifier, NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use k2_core::domains::{get_name, hostname_under_apex, DomainBinding, DomainName};
use rcgen::{CertificateParams, DistinguishedName, DnType, IsCa, KeyPair};

use crate::dns::proxy::proxy_request;
use crate::domains::renew;
use crate::domains::store::{self, AcmeConfig, InstalledPem};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::cli_name;

const PROD_DIR: &str = "https://acme-v02.api.letsencrypt.org/directory";
const STAGING_DIR: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";

/// The authoritative nameservers a DNS-01 TXT record must show on, every
/// one, before the public resolvers are asked (`wait_acme_txt_visible`):
/// the brand file's `zones.nameservers`.
pub const ACME_NAMESERVERS: &[&str] = k2_core::hosts::NAMESERVERS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengeKind {
    Dns01,
    Http01,
    TlsAlpn01,
}

pub fn acme_txt_relative_name(hostname: &str, apex: &str) -> String {
    if hostname == apex {
        "_acme-challenge".into()
    } else if let Some(rest) = hostname.strip_suffix(&format!(".{apex}")) {
        format!("_acme-challenge.{rest}")
    } else {
        "_acme-challenge".into()
    }
}

fn dns_wait_secs() -> u64 {
    std::env::var("K2_ACME_DNS_WAIT_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(90)
}

fn acme_directory(cfg: &AcmeConfig) -> String {
    if let Ok(v) = std::env::var("K2_ACME_DIRECTORY") {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    if std::env::var("K2_ACME_STAGING")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
    {
        return STAGING_DIR.to_string();
    }
    if let Some(d) = cfg.directory.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return d.to_string();
    }
    // Tests default to staging so a mistaken live run cannot burn prod.
    if cfg!(test) {
        STAGING_DIR.to_string()
    } else {
        PROD_DIR.to_string()
    }
}

fn reject_k2_dev(hostname: &str) -> Result<(), String> {
    if k2_core::hosts::in_zone(&hostname) {
        return Err(format!(
            "Connect {{label}}.{} names stay on {} — do not issue them here",
            k2_core::hosts::ZONE,
            k2_core::hosts::cert_broker_host()
        ));
    }
    Ok(())
}

pub fn select_challenge(binding: &DomainBinding, hostname: &str) -> Result<ChallengeKind, String> {
    if binding.dns_write {
        if crate::dns::proxy::tunnel_bearer_token().is_err() {
            return Err(
                concat!("DNS-01 needs a Connect tunnel token to plant TXT via ", cli_name!(), " dns — \
sign in to your account in Settings → Network → Server handle, or point the name here and use HTTP-01/:80 or TLS-ALPN/:443")
                    .into(),
            );
        }
        return Ok(ChallengeKind::Dns01);
    }
    if hostname_is_cname(hostname) {
        return Err(format!(
            "{hostname} is a CNAME — HTTP-01 follows it (often to a host with :80 closed). \
Attach this apex with dns_write so we DNS-01 _acme-challenge (the CNAME at the mail \
label is fine), or point an A at this box"
        ));
    }
    if std::env::var("K2_ACME_HTTP01")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
        // 0.46.8 (PB-A10): the :80 front holds the port and answers tokens.
        || crate::front443::http80::serving()
        || port_seems_free(80)
    {
        return Ok(ChallengeKind::Http01);
    }
    if port_seems_free(443) {
        return Ok(ChallengeKind::TlsAlpn01);
    }
    Err(
        "no ACME proof available: zone is not dns_write (DNS-01), :80 is closed (HTTP-01), \
and :443 is not free (TLS-ALPN). Attach a K2-hosted zone or open :80"
            .into(),
    )
}

/// True if `hostname` itself is a CNAME. `_acme-challenge.<host>` is a
/// different owner name — DNS-01 still works while `mail` is a CNAME.
fn hostname_is_cname(hostname: &str) -> bool {
    if std::env::var("K2_ACME_HOSTNAME_IS_CNAME")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
    {
        return true;
    }
    if cfg!(test) {
        return false;
    }
    lookup_cname(hostname)
}

fn lookup_cname(hostname: &str) -> bool {
    use crate::mail::dns_verify::BlockingResolver;
    use hickory_resolver::config::{ResolverConfig, ResolverOpts, CLOUDFLARE, GOOGLE};
    use hickory_resolver::proto::rr::RecordType;
    let mut config = ResolverConfig::udp_and_tcp(&GOOGLE);
    for ns in CLOUDFLARE.udp_and_tcp() {
        config.add_name_server(ns);
    }
    let Ok(resolver) = BlockingResolver::new(config, ResolverOpts::default()) else {
        return false;
    };
    let q = if hostname.ends_with('.') {
        hostname.to_string()
    } else {
        format!("{hostname}.")
    };
    match resolver.lookup(&q, RecordType::CNAME) {
        Ok(lookup) => !lookup.answers().is_empty(),
        Err(_) => false,
    }
}

fn port_seems_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// Manual issue / renew (`k2 cert issue|renew`, `k2 hostmail cert renew`).
/// Recorded in `renewal.json` like a background attempt.
pub fn issue_attached(hostname: &str) -> Result<InstalledPem, String> {
    let result = issue_attached_core(hostname);
    renew::record_manual(hostname, chrono::Utc::now().timestamp(), &result);
    result.map(|i| i.pem).map_err(|e| e.to_string())
}

/// The one issuer path for an attached name (manual and background).
/// Holds the name's [`renew::NameLock`] for the whole run. The box
/// store's certificate is reused (re-planted for mail) only while more
/// than [`renew::RENEW_WINDOW_SECS`] remain; inside the window a new
/// certificate is ordered.
pub(crate) fn issue_attached_core(hostname: &str) -> Result<renew::Issued, renew::IssueError> {
    use renew::IssueError;
    reject_k2_dev(hostname).map_err(IssueError::NotQualified)?;
    let (binding, name) = lookup_attached(hostname).map_err(IssueError::NotQualified)?;
    // 0.46.6 (PRD §6, test 4): a custom App name gets no ACME order before
    // its TXT proof and DNS check passed (state `issuing` or `live`).
    let app_name = k2_core::domains::app_of_role(&name.role).is_some();
    if app_name {
        app_name_may_issue(hostname).map_err(IssueError::NotQualified)?;
    }
    let _lock = renew::NameLock::try_acquire(hostname)
        .ok_or_else(|| IssueError::Busy(hostname.to_string()))?;
    if let Some(pem) = reusable_inventory(hostname, chrono::Utc::now().timestamp()) {
        plant_mail_if_needed(hostname, &name, &pem).map_err(IssueError::Plant)?;
        return Ok(renew::Issued { pem, ordered: false });
    }
    let kind = if app_name {
        select_app_challenge(&binding, hostname)
    } else {
        select_challenge(&binding, hostname)
    }
    .map_err(IssueError::Order)?;
    issue_with_challenge(hostname, &binding, &name, kind)
}

/// May K2 order a certificate for the custom App name `hostname` now?
/// Only once it is proven (`issuing`, or `live` for a renewal).
pub(crate) fn app_name_may_issue(hostname: &str) -> Result<(), String> {
    let d = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::domains::app_domain(&conn, hostname).map_err(|e| e.to_string())?
    }
    .ok_or_else(|| format!("{hostname} is not a custom App name"))?;
    match d.state.as_str() {
        k2_core::domains::STATE_ISSUING | k2_core::domains::STATE_LIVE => Ok(()),
        s => Err(format!(
            "{hostname} is not proven yet (state {s}): {PRODUCT_NAME} orders no certificate before its TXT record and DNS check pass \
             ({CLI_NAME} app domain check {} {hostname})",
            d.app
        )),
    }
}

/// Is `hostname` a custom App name K2 Connect verified for this box, with
/// DNS at this box's k2.dev name (Path B)?
pub(crate) fn app_name_via_relay(hostname: &str) -> bool {
    let Some(db) = k2_core::db::try_shared() else { return false };
    let conn = db.lock();
    k2_core::domains::app_domain(&conn, hostname).ok().flatten().is_some_and(|d| d.via_relay())
}

/// The proof for a custom App name (prd-app-custom-domains-v1 §7, vs-live
/// CD-A10), in order: DNS-01 when k2.dev hosts the zone (`dns_write`, not
/// pending); else TLS-ALPN-01 answered by the App TLS door (front443
/// passes the CA's `acme-tls/1` hello to it untouched; no :80 needed);
/// else HTTP-01 where :80 reaches this box.
pub fn select_app_challenge(binding: &DomainBinding, hostname: &str) -> Result<ChallengeKind, String> {
    if binding.dns_write && !binding.is_pending_ns() && crate::dns::proxy::tunnel_bearer_token().is_ok() {
        return Ok(ChallengeKind::Dns01);
    }
    // Path B (0.46.8, vs-live PB-A14): a name K2 Connect routes here is
    // reached through the relay; the E2E listener answers the CA's
    // `acme-tls/1` hello from the shared challenge registry. No front443,
    // no :80 needed (a desktop, a box whose :443 another server holds).
    if app_name_via_relay(hostname) && crate::tunnel_tls_listener::live_listener().is_some() {
        return Ok(ChallengeKind::TlsAlpn01);
    }
    if crate::apps::tls_door::serving() && crate::front443::serving() {
        return Ok(ChallengeKind::TlsAlpn01);
    }
    if std::env::var("K2_ACME_HTTP01")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
        || crate::front443::http80::serving()
        || port_seems_free(80)
    {
        return Ok(ChallengeKind::Http01);
    }
    Err(format!(
        "no ACME proof for {hostname}: its zone is not K2-hosted (DNS-01), the :443 front is not serving \
         (TLS-ALPN-01 through the App door: the owner runs {CLI_NAME} front enable), and :80 is closed (HTTP-01)"
    ))
}

/// The RFC 8737 TLS-ALPN-01 certificate for `hostname`: self-signed, the
/// name as its only SAN, and the critical `id-pe-acmeIdentifier`
/// extension carrying the SHA-256 of the key authorization.
pub(crate) fn alpn_challenge_pem(hostname: &str, key_auth_sha256: &[u8]) -> Result<(String, String), String> {
    let mut p = CertificateParams::new(vec![hostname.to_string()]).map_err(|e| e.to_string())?;
    p.custom_extensions = vec![rcgen::CustomExtension::new_acme_identifier(key_auth_sha256)];
    let key = KeyPair::generate().map_err(|e| e.to_string())?;
    let cert = p.self_signed(&key).map_err(|e| format!("challenge certificate: {e}"))?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// CAL44: a certificate for exactly ONE extra mail-family name
/// (autoconfig / autodiscover / mta-sts / ua-auto-config under a hosted
/// apex), through DNS-01 on a K2-hosted zone only. The name need not be
/// attached in `k2 domain`; the apex's binding supplies the zone.
///
/// Writes the PEMs to the box store (`~/.k2/certs/<name>/`) and NEVER
/// plants: the caller adds it to Stalwart as a non-default certificate.
/// Never Stalwart's ACME, never a SAN on the mail cert, never HTTP-01 /
/// TLS-ALPN (the box's :443 is Stalwart's or Caddy's).
pub fn issue_extra_name(hostname: &str, binding: &DomainBinding) -> Result<InstalledPem, String> {
    check_extra_name_issuable(hostname, binding)?;
    let kind = select_challenge(binding, hostname)?;
    if kind != ChallengeKind::Dns01 {
        return Err(format!(
            "{hostname}: per-name certificates use DNS-01 only (got {kind:?})"
        ));
    }
    let pem = if fake_enabled() {
        fake_issue(hostname, binding, kind)?
    } else {
        live_issue(hostname, binding, kind)?
    };
    store::install(hostname, &pem.chain_pem, &pem.key_pem)?;
    Ok(pem)
}

/// The refusals [`issue_extra_name`] makes before any network call.
pub(crate) fn check_extra_name_issuable(
    hostname: &str,
    binding: &DomainBinding,
) -> Result<(), String> {
    reject_k2_dev(hostname)?;
    if hostname.eq_ignore_ascii_case(&binding.apex) || !hostname_under_apex(hostname, &binding.apex)
    {
        return Err(format!(
            "{hostname} is not a name under the apex {} — per-name certificates cover \
             one sub-name each, never the apex",
            binding.apex
        ));
    }
    if !binding.dns_write {
        return Err(format!(
            "zone {} is not K2-hosted (not attached with DNS write) — {PRODUCT_NAME} issues per-name \
             certificates through DNS-01 on {} only",
            binding.apex,
            k2_core::hosts::nameservers_short()
        ));
    }
    if binding.is_pending_ns() {
        return Err(format!(
            "zone {} is not delegated to {} yet (pending_ns) — a DNS-01 \
             record planted there is not visible to the CA",
            binding.apex,
            k2_core::hosts::nameservers_short()
        ));
    }
    Ok(())
}

/// The box store's certificate when it is a live Let's Encrypt leaf for
/// `hostname` with at least [`renew::RENEW_WINDOW_SECS`] left.
fn reusable_inventory(hostname: &str, now: i64) -> Option<InstalledPem> {
    let installed = store::load(hostname)?;
    if !crate::domains::status::is_reusable_lets_encrypt(hostname, &installed.chain_pem) {
        return None;
    }
    let leaf = crate::domains::status::pem_leaf_info(&installed.chain_pem)?;
    if renew::needs_renewal(leaf.not_after, now) {
        return None;
    }
    Some(installed)
}

fn plant_mail_if_needed(
    hostname: &str,
    name: &DomainName,
    pem: &InstalledPem,
) -> Result<(), String> {
    if name.role != k2_core::domains::ROLE_MAIL {
        return Ok(());
    }
    store::plant_mail_pem(hostname, &pem.chain_pem, &pem.key_pem)?;
    crate::domains::status::reject_live_self_signed(hostname)?;
    // K2's issuer just planted and loaded the certificate of the primary mail
    // host: this is a K2-issuer box. Stalwart ACME → Manual (never fails the
    // plant; retried at the next renew / boot). A second mail host doesn't
    // decide who owns the mail certificate: under the same apex it would find
    // the primary's Stalwart Domain and switch off the ACME that renews it.
    if store::is_mail_primary(hostname) {
        crate::mail::cert_owner::after_k2_plant(hostname);
    }
    Ok(())
}

/// Test helper (other modules): a Let's-Encrypt-like PEM for `hostname`
/// (90 days), as the box store would hold one from K2's issuer.
#[cfg(test)]
pub(crate) fn test_le_pem(hostname: &str) -> InstalledPem {
    let mut ca_params =
        CertificateParams::new(vec!["Let's Encrypt R11".to_string()]).expect("ca params");
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::OrganizationName, "Let's Encrypt");
    ca_dn.push(DnType::CommonName, "R11");
    ca_params.distinguished_name = ca_dn;
    ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().expect("ca key");
    let ca = ca_params.self_signed(&ca_key).expect("ca");
    let mut leaf = CertificateParams::new(vec![hostname.to_string()]).expect("leaf params");
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, hostname.to_string());
    leaf.distinguished_name = dn;
    let leaf_key = KeyPair::generate().expect("leaf key");
    let cert = leaf.signed_by(&leaf_key, &ca, &ca_key).expect("sign");
    InstalledPem {
        hostname: hostname.to_string(),
        chain_pem: format!("{}{}", cert.pem(), ca.pem()),
        key_pem: leaf_key.serialize_pem(),
    }
}

/// [`test_le_pem`] with real dates: valid for 90 days up to `not_after`.
#[cfg(test)]
pub(crate) fn test_le_pem_until(hostname: &str, not_after: i64) -> InstalledPem {
    let ymd = |t: i64| {
        use chrono::Datelike;
        let d = chrono::DateTime::from_timestamp(t, 0).expect("ts").date_naive();
        rcgen::date_time_ymd(d.year(), d.month() as u8, d.day() as u8)
    };
    let mut ca_params =
        CertificateParams::new(vec!["Let's Encrypt R11".to_string()]).expect("ca params");
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::OrganizationName, "Let's Encrypt");
    ca_dn.push(DnType::CommonName, "R11");
    ca_params.distinguished_name = ca_dn;
    ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().expect("ca key");
    let ca = ca_params.self_signed(&ca_key).expect("ca");
    let mut leaf = CertificateParams::new(vec![hostname.to_string()]).expect("leaf params");
    leaf.not_before = ymd(not_after - 90 * 86_400);
    leaf.not_after = ymd(not_after);
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, hostname.to_string());
    leaf.distinguished_name = dn;
    let leaf_key = KeyPair::generate().expect("leaf key");
    let cert = leaf.signed_by(&leaf_key, &ca, &ca_key).expect("sign");
    InstalledPem {
        hostname: hostname.to_string(),
        chain_pem: format!("{}{}", cert.pem(), ca.pem()),
        key_pem: leaf_key.serialize_pem(),
    }
}

fn lookup_attached(hostname: &str) -> Result<(DomainBinding, DomainName), String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let name = get_name(&conn, hostname)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("hostname '{hostname}' is not attached"))?;
    let binding = k2_core::domains::get_binding(&conn, &name.apex)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("apex '{}' is not attached", name.apex))?;
    if !hostname_under_apex(hostname, &binding.apex) {
        return Err(format!(
            "hostname '{hostname}' is not under apex {}",
            binding.apex
        ));
    }
    Ok((binding, name))
}

fn issue_with_challenge(
    hostname: &str,
    binding: &DomainBinding,
    name: &DomainName,
    kind: ChallengeKind,
) -> Result<renew::Issued, renew::IssueError> {
    use renew::IssueError;
    ORDERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let pem = if fake_enabled() {
        fake_issue(hostname, binding, kind)
    } else {
        live_issue(hostname, binding, kind)
    }
    .map_err(IssueError::Order)?;
    store::install(hostname, &pem.chain_pem, &pem.key_pem).map_err(IssueError::Order)?;
    plant_mail_if_needed(hostname, name, &pem).map_err(IssueError::Plant)?;
    if k2_core::domains::app_of_role(&name.role).is_some() {
        // A custom App name's new certificate is served from now on.
        crate::front443::rebuild_now();
    }
    Ok(renew::Issued { pem, ordered: true })
}

/// Every ACME order this process started (fake or live): the test spy for
/// "no order before the proof" (PRD test 4).
pub(crate) static ORDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Where an order goes. Production: the configured directory and the
/// public roots. Tests: a Pebble instance and its CA (`root_pem`).
#[derive(Debug, Clone, Default)]
pub(crate) struct AcmeEnv {
    pub directory: Option<String>,
    pub root_pem: Option<std::path::PathBuf>,
}

fn fake_enabled() -> bool {
    std::env::var("K2_ACME_FAKE")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
        || cfg!(test)
}

fn fake_issue(
    hostname: &str,
    binding: &DomainBinding,
    kind: ChallengeKind,
) -> Result<InstalledPem, String> {
    if kind == ChallengeKind::Dns01 {
        let rec = plant_txt(binding, hostname, "fake-dns01-token")?;
        std::thread::sleep(Duration::from_secs(dns_wait_secs().min(1)));
        let _ = delete_txt(&rec);
    }
    mint_fake_le(hostname)
}

fn mint_fake_le(hostname: &str) -> Result<InstalledPem, String> {
    let mut ca_params =
        CertificateParams::new(vec!["Let's Encrypt Fake CA".to_string()]).map_err(|e| e.to_string())?;
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, "Let's Encrypt Fake");
    ca_params.distinguished_name = ca_dn;
    ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().map_err(|e| e.to_string())?;
    let ca = ca_params.self_signed(&ca_key).map_err(|e| e.to_string())?;

    let mut leaf = CertificateParams::new(vec![hostname.to_string()]).map_err(|e| e.to_string())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, hostname.to_string());
    leaf.distinguished_name = dn;
    let leaf_key = KeyPair::generate().map_err(|e| e.to_string())?;
    let cert = leaf
        .signed_by(&leaf_key, &ca, &ca_key)
        .map_err(|e| e.to_string())?;
    Ok(InstalledPem {
        hostname: hostname.to_string(),
        chain_pem: format!("{}{}", cert.pem(), ca.pem()),
        key_pem: leaf_key.serialize_pem(),
    })
}

fn live_issue(
    hostname: &str,
    binding: &DomainBinding,
    kind: ChallengeKind,
) -> Result<InstalledPem, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("acme runtime: {e}"))?;
    rt.block_on(live_issue_async(hostname, binding, kind, &AcmeEnv::default()))
}

pub(crate) async fn live_issue_async(
    hostname: &str,
    binding: &DomainBinding,
    kind: ChallengeKind,
    env: &AcmeEnv,
) -> Result<InstalledPem, String> {
    let cfg = store::load_acme_config();
    let directory = env.directory.clone().unwrap_or_else(|| acme_directory(&cfg));
    let builder = || match &env.root_pem {
        Some(p) => Account::builder_with_root(p),
        None => Account::builder(),
    };
    let contacts: Vec<String> = cfg
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|e| {
            if e.starts_with("mailto:") {
                e.to_string()
            } else {
                format!("mailto:{e}")
            }
        })
        .into_iter()
        .collect();
    let contact_refs: Vec<&str> = contacts.iter().map(|s| s.as_str()).collect();

    let (account, creds) = if let Ok(raw) = std::fs::read_to_string(store::acme_account_path()) {
        let creds: instant_acme::AccountCredentials =
            serde_json::from_str(&raw).map_err(|e| format!("acme account: {e}"))?;
        let account = builder()
            .map_err(|e| format!("acme account builder: {e}"))?
            .from_credentials(creds)
            .await
            .map_err(|e| format!("acme restore account: {e}"))?;
        (account, None)
    } else {
        builder()
            .map_err(|e| format!("acme account builder: {e}"))?
            .create(
                &NewAccount {
                    contact: &contact_refs,
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                directory.clone(),
                None,
            )
            .await
            .map(|(a, c)| (a, Some(c)))
            .map_err(|e| format!("acme create account: {e}"))?
    };
    if let Some(creds) = creds {
        if let Ok(body) = serde_json::to_string_pretty(&creds) {
            let _ = store::save_acme_config(&cfg);
            let dir = store::certs_root();
            let _ = std::fs::create_dir_all(&dir);
            if let Err(e) = store::save_acme_account(&body) {
                k2_core::log_debug!("[domains/acme] save account credentials: {e}");
            }
        }
    }

    let identifiers = vec![Identifier::Dns(hostname.to_string())];
    let mut order = account
        .new_order(&NewOrder::new(&identifiers))
        .await
        .map_err(|e| format!("acme new order: {e}"))?;

    let challenge_ty = match kind {
        ChallengeKind::Dns01 => ChallengeType::Dns01,
        ChallengeKind::Http01 => ChallengeType::Http01,
        ChallengeKind::TlsAlpn01 => ChallengeType::TlsAlpn01,
    };

    let mut planted: Option<String> = None;
    let mut http_guard: Option<Http01Guard> = None;
    let mut alpn_guard: Option<crate::apps::tls_door::Challenge> = None;
    let mut authorizations = order.authorizations();
    while let Some(result) = authorizations.next().await {
        let mut authz = result.map_err(|e| format!("acme authz: {e}"))?;
        match authz.status {
            instant_acme::AuthorizationStatus::Pending => {}
            instant_acme::AuthorizationStatus::Valid => continue,
            other => return Err(format!("acme authorization {other:?}")),
        }
        let mut challenge = authz
            .challenge(challenge_ty.clone())
            .ok_or_else(|| format!("ACME server offered no {kind:?} challenge"))?;
        match kind {
            ChallengeKind::Dns01 => {
                let txt = challenge.key_authorization().dns_value();
                purge_existing_acme_txt(binding, hostname);
                let rec = plant_txt(binding, hostname, &txt)?;
                planted = Some(rec.clone());
                // Hickory's default Resolver starts a tokio runtime.
                // live_issue already block_on's one — nested Runtime::new
                // panics "Cannot start a runtime from within a runtime"
                // (scratch-le1 field test). Wait on a blocking thread.
                let binding_c = binding.clone();
                let hostname_c = hostname.to_string();
                let txt_c = txt.clone();
                let vis = tokio::task::spawn_blocking(move || {
                    wait_acme_txt_visible(&binding_c, &hostname_c, &txt_c)
                })
                .await
                .map_err(|e| format!("txt wait worker: {e}"))?;
                if let Err(e) = vis {
                    let _ = delete_txt(&rec);
                    return Err(e);
                }
            }
            ChallengeKind::Http01 => {
                let token = challenge.token.clone();
                let body = challenge.key_authorization().as_str().to_string();
                http_guard = Some(Http01Guard::spawn(&token, &body)?);
            }
            ChallengeKind::TlsAlpn01 => {
                // 0.46.6 (CD-A10): the App TLS door answers the CA's
                // `acme-tls/1` hello for this name with the RFC 8737
                // certificate while the guard lives; front443 routes the
                // name (state `issuing`) to the door untouched.
                let digest = challenge.key_authorization().digest();
                let (chain, key) = alpn_challenge_pem(hostname, digest.as_ref())?;
                let ck = crate::apps::tls_door::certified_key(&chain, &key)?;
                alpn_guard = Some(crate::apps::tls_door::Challenge::register(hostname, ck));
            }
        }
        challenge
            .set_ready()
            .await
            .map_err(|e| format!("acme set_ready: {e}"))?;
    }
    drop(authorizations);

    let status = order
        .poll_ready(&RetryPolicy::default())
        .await
        .map_err(|e| format!("acme poll: {e}"))?;
    if let Some(id) = planted.take() {
        let _ = delete_txt(&id);
    }
    drop(http_guard);
    drop(alpn_guard);

    let mut params =
        CertificateParams::new(vec![hostname.to_string()]).map_err(|e| e.to_string())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, hostname.to_string());
    params.distinguished_name = dn;
    let key = KeyPair::generate().map_err(|e| e.to_string())?;
    let csr = params
        .serialize_request(&key)
        .map_err(|e| format!("csr: {e}"))?;

    // Ready → finalize. Valid → cert already issued (scratch-le3: finalize
    // returned orderNotReady status=valid). Invalid stays an error.
    match status {
        OrderStatus::Ready => {
            if let Err(e) = order.finalize_csr(csr.der()).await {
                let msg = e.to_string().to_ascii_lowercase();
                if !(msg.contains("valid") && msg.contains("notready")
                    || msg.contains("order's status (\"valid\")")
                    || msg.contains("status (\"valid\")"))
                {
                    return Err(format!("acme finalize: {e}"));
                }
            }
        }
        OrderStatus::Valid => {}
        other => return Err(format!("acme order not ready: {other:?}")),
    }
    let chain = order
        .poll_certificate(&RetryPolicy::default())
        .await
        .map_err(|e| format!("acme certificate: {e}"))?;
    Ok(InstalledPem {
        hostname: hostname.to_string(),
        chain_pem: chain,
        key_pem: key.serialize_pem(),
    })
}

fn acme_txt_fqdn(hostname: &str, apex: &str) -> String {
    let rel = acme_txt_relative_name(hostname, apex);
    if hostname == apex {
        format!("_acme-challenge.{apex}")
    } else {
        format!("{rel}.{apex}")
    }
}

/// Wait on **authoritative** ns1+ns2 first. Querying 8.8.8.8 before ns2
/// has the name caches NXDOMAIN for SOA minimum (3600s) — scratch-le2
/// Google served ns2 SOA 2026091922. Dual-syncd CAS can skip ns2.
fn wait_acme_txt_visible(binding: &DomainBinding, hostname: &str, value: &str) -> Result<(), String> {
    let fqdn = acme_txt_fqdn(hostname, &binding.apex);
    let budget = dns_wait_secs().max(90);
    let deadline = std::time::Instant::now() + Duration::from_secs(budget);
    while std::time::Instant::now() < deadline {
        // Every nameserver is asked on each round, as before.
        let seen: Vec<bool> = ACME_NAMESERVERS.iter().map(|ns| txt_has_at_ns(ns, &fqdn, value)).collect();
        if seen.iter().all(|s| *s) {
            let g = txt_has_google(&fqdn, value);
            let c = txt_has_cloudflare(&fqdn, value);
            if g && c {
                std::thread::sleep(Duration::from_secs(15));
                if txt_has_google(&fqdn, value) && txt_has_cloudflare(&fqdn, value) {
                    return Ok(());
                }
            }
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    Err(format!(
        "planted _acme-challenge TXT but {} do not {} have {fqdn} \
(then 8.8.8.8+1.1.1.1) after {budget}s (zone {}). Dual-syncd lag — do not query public DNS \
until {} NS have it (NXDOMAIN cache). Fresh hostname. Do not retry HTTP-01",
        k2_core::hosts::nameservers_listed(),
        if ACME_NAMESERVERS.len() == 2 { "both" } else { "all" },
        binding.zone_id.as_deref().unwrap_or("?"),
        if ACME_NAMESERVERS.len() == 2 { "both" } else { "all" },
    ))
}

fn txt_matches(recs: &[Vec<String>], want: &str) -> bool {
    recs.iter().any(|chunks| {
        let s = chunks.concat();
        s == want || s.trim_matches('"') == want
    })
}

fn txt_has_google(fqdn: &str, want: &str) -> bool {
    use crate::mail::dns_verify::{DnsResolver, SystemResolver};
    let Ok(r) = SystemResolver::google_nocache() else {
        return false;
    };
    r.txt(fqdn).ok().is_some_and(|recs| txt_matches(&recs, want))
}

fn txt_has_cloudflare(fqdn: &str, want: &str) -> bool {
    use crate::mail::dns_verify::{DnsResolver, SystemResolver};
    let Ok(r) = SystemResolver::cloudflare_nocache() else {
        return false;
    };
    r.txt(fqdn).ok().is_some_and(|recs| txt_matches(&recs, want))
}

fn txt_has_at_ns(ns_host: &str, fqdn: &str, want: &str) -> bool {
    use crate::mail::dns_verify::{txt_answers, BlockingResolver, DnsResolver, SystemResolver};
    use hickory_resolver::config::{NameServerConfig, ResolverConfig, ResolverOpts};
    use hickory_resolver::proto::rr::RecordType;
    let Ok(boot) = SystemResolver::google_nocache() else {
        return false;
    };
    let Ok(ips) = boot.a(ns_host) else {
        return false;
    };
    if ips.is_empty() {
        return false;
    }
    // UDP only, port 53 (as with hickory 0.24's NameServerConfig::new(.., Protocol::Udp)).
    let config = ResolverConfig::from_name_servers(
        ips.into_iter().map(|ip| NameServerConfig::udp(ip.into())).collect(),
    );
    let mut opts = ResolverOpts::default();
    opts.cache_size = 0;
    let Ok(resolver) = BlockingResolver::new(config, opts) else {
        return false;
    };
    let q = if fqdn.ends_with('.') {
        fqdn.to_string()
    } else {
        format!("{fqdn}.")
    };
    match resolver.lookup(&q, RecordType::TXT) {
        Ok(lookup) => txt_answers(&lookup).iter().any(|chunks| {
            let s = chunks.concat();
            s == want || s.trim_matches('"') == want
        }),
        Err(_) => false,
    }
}

fn purge_existing_acme_txt(binding: &DomainBinding, hostname: &str) {
    let Some(zone_id) = binding.zone_id.as_deref().filter(|s| !s.is_empty()) else {
        return;
    };
    let rel = acme_txt_relative_name(hostname, &binding.apex);
    let path = format!("/api/dns/zones/{zone_id}");
    let Ok(resp) = proxy_request("GET", &path, Some("k2-acme"), None) else {
        return;
    };
    for id in acme_txt_record_ids(&resp.body, &rel, &binding.apex) {
        let _ = delete_txt(&id);
    }
}

/// `true` iff a zone record's `name` is exactly this order's challenge
/// owner name `rel` (`_acme-challenge` at the apex, `_acme-challenge.<sub>`
/// below it), written relative or as `<rel>.<apex>`; case, surrounding
/// space and a trailing dot are ignored.
///
/// Exact on purpose. Several servers on one account can share a zone, each
/// with write, so a prefix or suffix match would delete another server's
/// in-flight challenge: at the apex, `_acme-challenge.` prefixes every
/// subdomain's challenge name. The records listing carries no per-server
/// owner, so a stale value at this exact name is still removed, whoever
/// planted it.
fn is_acme_challenge_name(name: &str, rel: &str, apex: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches('.').to_ascii_lowercase();
    let (name, rel, apex) = (norm(name), norm(rel), norm(apex));
    if rel.is_empty() {
        return false;
    }
    name == rel || (!apex.is_empty() && name == format!("{rel}.{apex}"))
}

fn acme_txt_record_ids(body: &str, rel: &str, apex: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::json!({}));
    let mut ids = Vec::new();
    let mut arrays: Vec<&Vec<serde_json::Value>> = Vec::new();
    if let Some(a) = v.get("records").and_then(|x| x.as_array()) {
        arrays.push(a);
    }
    if let Some(a) = v.pointer("/zone/records").and_then(|x| x.as_array()) {
        arrays.push(a);
    }
    if let Some(a) = v.as_array() {
        arrays.push(a);
    }
    for arr in arrays {
        for rec in arr {
            let ty = rec
                .get("type")
                .or_else(|| rec.get("record_type"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if !ty.eq_ignore_ascii_case("TXT") {
                continue;
            }
            let name = rec.get("name").and_then(|x| x.as_str()).unwrap_or("");
            if is_acme_challenge_name(name, rel, apex) {
                if let Some(id) = rec.get("id").and_then(|x| x.as_str()) {
                    ids.push(id.to_string());
                }
            }
        }
    }
    ids
}

fn plant_txt(binding: &DomainBinding, hostname: &str, value: &str) -> Result<String, String> {
    let zone_id = binding
        .zone_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "dns_write binding has no zone id — cannot plant TXT".to_string())?;
    let name = acme_txt_relative_name(hostname, &binding.apex);
    let body = serde_json::json!({
        "type": "TXT",
        "name": name,
        "content": value,
        "ttl": 60,
    })
    .to_string();
    let path = format!("/api/dns/zones/{zone_id}/records");
    let resp = proxy_request("POST", &path, Some("k2-acme"), Some(&body))?;
    if resp.status != 200 && resp.status != 201 {
        return Err(format!(
            "plant _acme-challenge TXT failed HTTP {}: {}",
            resp.status, resp.body
        ));
    }
    let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap_or(serde_json::json!({}));
    v.pointer("/record/id")
        .or_else(|| v.get("id"))
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "plant TXT succeeded but response had no record id".to_string())
}

fn delete_txt(record_id: &str) -> Result<(), String> {
    let path = format!("/api/dns/records/{record_id}");
    let resp = proxy_request("DELETE", &path, Some("k2-acme"), None)?;
    if resp.status == 200 || resp.status == 204 || resp.status == 404 {
        Ok(())
    } else {
        Err(format!(
            "delete ACME TXT {record_id} HTTP {}: {}",
            resp.status, resp.body
        ))
    }
}

/// An HTTP-01 answer while it lives: registered with the :80 front when it
/// holds the port (0.46.8, PB-A10), else a listener bound for this order.
enum Http01Guard {
    Front(#[allow(dead_code)] crate::front443::http80::Http01Token),
    Bound { stop: Arc<Mutex<bool>> },
}

impl Http01Guard {
    fn spawn(token: &str, body: &str) -> Result<Self, String> {
        if crate::front443::http80::serving() {
            return Ok(Self::Front(crate::front443::http80::Http01Token::register(token, body)));
        }
        let port: u16 = std::env::var("K2_ACME_HTTP_PORT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(80);
        let listener = TcpListener::bind(("0.0.0.0", port))
            .or_else(|_| TcpListener::bind(("127.0.0.1", port)))
            .map_err(|e| {
                format!("HTTP-01 cannot bind :{port} ({e}) — open :80 or use DNS-01")
            })?;
        let _ = listener.set_nonblocking(true);
        let stop = Arc::new(Mutex::new(false));
        let stop_c = Arc::clone(&stop);
        let path = format!("/.well-known/acme-challenge/{token}");
        let payload = body.to_string();
        std::thread::spawn(move || loop {
            if *stop_c.lock().unwrap() {
                break;
            }
            match listener.accept() {
                Ok((mut sock, _)) => {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let ok = req.contains(&path);
                    let resp = if ok {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                            payload.len()
                        )
                    } else {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    };
                    let _ = sock.write_all(resp.as_bytes());
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        });
        Ok(Self::Bound { stop })
    }
}

impl Drop for Http01Guard {
    fn drop(&mut self) {
        if let Self::Bound { stop } = self {
            if let Ok(mut g) = stop.lock() {
                *g = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_txt_name_for_mail_and_apex() {
        assert_eq!(
            acme_txt_relative_name("lumon.io", "lumon.io"),
            "_acme-challenge"
        );
        assert_eq!(
            acme_txt_relative_name("mail.lumon.io", "lumon.io"),
            "_acme-challenge.mail"
        );
        assert_eq!(
            acme_txt_relative_name("a.b.lumon.io", "lumon.io"),
            "_acme-challenge.a.b"
        );
        assert_eq!(
            acme_txt_fqdn("scratch-acme.discover-nocode.com", "discover-nocode.com"),
            "_acme-challenge.scratch-acme.discover-nocode.com"
        );
        assert_eq!(
            acme_txt_fqdn("lumon.io", "lumon.io"),
            "_acme-challenge.lumon.io"
        );
    }

    #[test]
    fn acme_txt_record_ids_picks_txt_for_relative_name() {
        let body = r#"{"records":[
            {"id":"a","type":"CNAME","name":"scratch-le2"},
            {"id":"b","type":"TXT","name":"_acme-challenge.scratch-le2"},
            {"id":"c","type":"TXT","name":"_acme-challenge.other"}
        ]}"#;
        assert_eq!(
            acme_txt_record_ids(body, "_acme-challenge.scratch-le2", "example.com"),
            vec!["b".to_string()]
        );
    }

    /// A zone listing as the records API returns it (relative, lowercase
    /// names), plus a few other spellings of the same owner names (FQDN,
    /// trailing dot, capitals) and names that only look alike.
    fn challenge_zone_body() -> &'static str {
        r#"{"records":[
            {"id":"apex","type":"TXT","name":"_acme-challenge"},
            {"id":"apex-fqdn","type":"TXT","name":"_ACME-Challenge.Example.com."},
            {"id":"mail","type":"TXT","name":"_acme-challenge.mail"},
            {"id":"mail-fqdn","type":"TXT","name":"_acme-challenge.mail.example.com"},
            {"id":"acv","type":"TXT","name":"_acme-challenge.acv"},
            {"id":"deep","type":"TXT","name":"_acme-challenge.mail.other"},
            {"id":"glued","type":"TXT","name":"x_acme-challenge"},
            {"id":"glued-sub","type":"TXT","name":"x_acme-challenge.mail"},
            {"id":"nested","type":"TXT","name":"a._acme-challenge.mail"},
            {"id":"apex-cname","type":"CNAME","name":"_acme-challenge"}
        ]}"#
    }

    #[test]
    fn apex_challenge_purge_touches_only_the_apex_name() {
        let ids = acme_txt_record_ids(challenge_zone_body(), "_acme-challenge", "example.com");
        assert_eq!(ids, vec!["apex".to_string(), "apex-fqdn".to_string()]);
    }

    #[test]
    fn subdomain_challenge_purge_leaves_the_apex_and_siblings() {
        let ids =
            acme_txt_record_ids(challenge_zone_body(), "_acme-challenge.mail", "example.com");
        assert_eq!(ids, vec!["mail".to_string(), "mail-fqdn".to_string()]);
    }

    #[test]
    fn challenge_name_match_is_exact_after_normalising() {
        let apex = "example.com";
        for same in [
            "_acme-challenge",
            "_acme-challenge.",
            "_ACME-CHALLENGE",
            " _acme-challenge ",
            "_acme-challenge.example.com",
            "_acme-challenge.EXAMPLE.com.",
        ] {
            assert!(is_acme_challenge_name(same, "_acme-challenge", apex), "{same:?}");
        }
        for other in [
            "_acme-challenge.mail",
            "_acme-challenge.acv",
            "x_acme-challenge",
            "a._acme-challenge",
            "_acme-challenge.example.com.example.com",
            "_acme-challenge.other.com",
            "",
            "@",
        ] {
            assert!(!is_acme_challenge_name(other, "_acme-challenge", apex), "{other:?}");
        }
        for same in [
            "_acme-challenge.mail",
            "_Acme-Challenge.Mail.",
            "_acme-challenge.mail.example.com",
        ] {
            assert!(is_acme_challenge_name(same, "_acme-challenge.mail", apex), "{same:?}");
        }
        for other in [
            "_acme-challenge",
            "_acme-challenge.acv",
            "_acme-challenge.mail.other",
            "x_acme-challenge.mail",
            "a._acme-challenge.mail",
            "mail",
        ] {
            assert!(!is_acme_challenge_name(other, "_acme-challenge.mail", apex), "{other:?}");
        }
    }

    /// `(id, name, content)` rows of a records API kept in memory.
    type FakeZone = std::rc::Rc<std::cell::RefCell<Vec<(String, String, String)>>>;

    /// `GET /api/dns/zones/{id}` lists, `POST .../records` adds,
    /// `DELETE /api/dns/records/{id}` removes; anything else panics.
    fn install_fake_zone(
        zone_id: &'static str,
        rows: &[(&str, &str, &str)],
    ) -> (FakeZone, crate::dns::proxy::FakeDnsApiGuard) {
        use crate::dns::proxy::{set_fake_dns_api, DnsHttpResponse};
        let zone: FakeZone = std::rc::Rc::new(std::cell::RefCell::new(
            rows.iter()
                .map(|(id, name, content)| (id.to_string(), name.to_string(), content.to_string()))
                .collect(),
        ));
        let z = zone.clone();
        let next = std::cell::Cell::new(0u32);
        let guard = set_fake_dns_api(move |method, path, body| {
            let ok = |body: String| Ok(DnsHttpResponse { status: 200, body });
            if method == "GET" && path == format!("/api/dns/zones/{zone_id}") {
                let records: Vec<serde_json::Value> = z
                    .borrow()
                    .iter()
                    .map(|(id, name, content)| {
                        serde_json::json!({"id": id, "type": "TXT", "name": name, "content": content})
                    })
                    .collect();
                return ok(serde_json::json!({"zone": {"id": zone_id}, "records": records}).to_string());
            }
            if method == "POST" && path == format!("/api/dns/zones/{zone_id}/records") {
                let v: serde_json::Value =
                    serde_json::from_str(body.expect("POST body")).expect("POST json");
                next.set(next.get() + 1);
                let id = format!("planted-{}", next.get());
                z.borrow_mut().push((
                    id.clone(),
                    v["name"].as_str().expect("name").to_string(),
                    v["content"].as_str().expect("content").to_string(),
                ));
                return ok(serde_json::json!({"record": {"id": id}}).to_string());
            }
            if method == "DELETE" {
                let id = path.strip_prefix("/api/dns/records/").expect("delete path");
                z.borrow_mut().retain(|(rid, _, _)| rid != id);
                return ok("{}".to_string());
            }
            panic!("unexpected DNS API call {method} {path}");
        });
        (zone, guard)
    }

    fn zone_rows(zone: &FakeZone) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            zone.borrow().iter().map(|(_, n, c)| (n.clone(), c.clone())).collect();
        v.sort();
        v
    }

    fn row(name: &str, content: &str) -> (String, String) {
        (name.to_string(), content.to_string())
    }

    fn writable_binding(apex: &str) -> DomainBinding {
        DomainBinding {
            apex: apex.into(),
            zone_id: Some("zone-shared".into()),
            dns_write: true,
            created_at: 0,
            status: None,
            nameservers: Vec::new(),
            auto_created: false,
        }
    }

    /// Two servers on one account share a zone. This one issues for the
    /// apex while the other has challenges in flight for `mail` and `acv`:
    /// those stay; this server's leftover at the apex name goes.
    #[test]
    fn apex_issue_keeps_another_servers_pending_challenges() {
        let (zone, _api) = install_fake_zone(
            "zone-shared",
            &[
                ("other-mail", "_acme-challenge.mail", "other-server-mail"),
                ("other-acv", "_acme-challenge.acv", "other-server-acv"),
                ("unrelated", "x_acme-challenge", "not-a-challenge"),
                ("stale-apex", "_acme-challenge", "leftover-from-an-earlier-try"),
            ],
        );
        let binding = writable_binding("example.com");
        purge_existing_acme_txt(&binding, "example.com");
        let planted = plant_txt(&binding, "example.com", "this-server-apex").expect("plant");
        assert_eq!(
            zone_rows(&zone),
            vec![
                row("_acme-challenge", "this-server-apex"),
                row("_acme-challenge.acv", "other-server-acv"),
                row("_acme-challenge.mail", "other-server-mail"),
                row("x_acme-challenge", "not-a-challenge"),
            ]
        );
        // Cleanup after issuance removes only the record this order planted.
        delete_txt(&planted).expect("delete");
        assert_eq!(
            zone_rows(&zone),
            vec![
                row("_acme-challenge.acv", "other-server-acv"),
                row("_acme-challenge.mail", "other-server-mail"),
                row("x_acme-challenge", "not-a-challenge"),
            ]
        );
    }

    /// A subdomain order leaves the apex's challenge, its siblings and
    /// names that merely contain its own alone.
    #[test]
    fn subdomain_issue_keeps_the_apex_and_sibling_challenges() {
        let (zone, _api) = install_fake_zone(
            "zone-shared",
            &[
                ("other-apex", "_acme-challenge", "other-server-apex"),
                ("other-acv", "_acme-challenge.acv", "other-server-acv"),
                ("nested", "a._acme-challenge.mail", "not-this-name"),
                ("deeper", "_acme-challenge.mail.other", "other-server-deeper"),
                ("stale-mail", "_acme-challenge.mail", "leftover-from-an-earlier-try"),
            ],
        );
        let binding = writable_binding("example.com");
        purge_existing_acme_txt(&binding, "mail.example.com");
        plant_txt(&binding, "mail.example.com", "this-server-mail").expect("plant");
        assert_eq!(
            zone_rows(&zone),
            vec![
                row("_acme-challenge", "other-server-apex"),
                row("_acme-challenge.acv", "other-server-acv"),
                row("_acme-challenge.mail", "this-server-mail"),
                row("_acme-challenge.mail.other", "other-server-deeper"),
                row("a._acme-challenge.mail", "not-this-name"),
            ]
        );
    }

    #[test]
    fn k2_dev_names_are_rejected() {
        assert!(reject_k2_dev("acme.k2.dev").is_err());
        assert!(reject_k2_dev("acme.k5.dev").is_err(), "k5.dev is ours too");
        assert!(reject_k2_dev("mail.acme.k5.dev").is_err());
        assert!(reject_k2_dev("mail.lumon.io").is_ok());
    }

    #[test]
    fn fake_le_cert_is_not_rcgen() {
        let pem = mint_fake_le("mail.example.com").expect("mint");
        assert!(pem.chain_pem.contains("BEGIN CERTIFICATE"));
        assert!(pem.key_pem.contains("BEGIN"));
        assert!(
            !pem.chain_pem.to_ascii_lowercase().contains("rcgen"),
            "fake leaf must not look like rcgen"
        );
    }

    fn mint_le_like(hostname: &str) -> InstalledPem {
        let mut ca_params =
            CertificateParams::new(vec!["Let's Encrypt Authority X3".to_string()]).expect("ca params");
        let mut ca_dn = DistinguishedName::new();
        ca_dn.push(DnType::OrganizationName, "Let's Encrypt");
        ca_dn.push(DnType::CommonName, "Let's Encrypt Authority X3");
        ca_params.distinguished_name = ca_dn;
        ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_key = KeyPair::generate().expect("ca key");
        let ca = ca_params.self_signed(&ca_key).expect("ca");

        let mut leaf = CertificateParams::new(vec![hostname.to_string()]).expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, hostname.to_string());
        leaf.distinguished_name = dn;
        let leaf_key = KeyPair::generate().expect("leaf key");
        let cert = leaf
            .signed_by(&leaf_key, &ca, &ca_key)
            .expect("sign");
        InstalledPem {
            hostname: hostname.to_string(),
            chain_pem: format!("{}{}", cert.pem(), ca.pem()),
            key_pem: leaf_key.serialize_pem(),
        }
    }

    fn attach_mail(apex: &str, hostname: &str) {
        let _ = k2_core::db::init_for_tests();
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::domains::upsert_binding(&conn, apex, None, false).unwrap();
        k2_core::domains::upsert_name(&conn, hostname, apex, k2_core::domains::ROLE_MAIL).unwrap();
    }

    #[test]
    fn inventory_le_pem_is_reusable_fake_ca_is_not() {
        let le = mint_le_like("mail.example.com");
        assert!(
            crate::domains::status::is_reusable_lets_encrypt("mail.example.com", &le.chain_pem),
            "LE-like leaf must skip ACME: issuer parse failed?"
        );
        assert!(
            !crate::domains::status::is_reusable_lets_encrypt("other.example.com", &le.chain_pem),
            "SAN mismatch must not skip ACME"
        );
        let fake = mint_fake_le("mail.example.com").expect("fake");
        assert!(
            !crate::domains::status::is_reusable_lets_encrypt("mail.example.com", &fake.chain_pem),
            "Let's Encrypt Fake CA must not skip ACME"
        );
    }

    #[test]
    fn issue_skips_acme_when_inventory_is_lets_encrypt() {
        let _home = crate::test_support::TempHome::new();
        attach_mail("skip-acme.test", "mail.skip-acme.test");
        let le = mint_le_like("mail.skip-acme.test");
        store::install("mail.skip-acme.test", &le.chain_pem, &le.key_pem).expect("install");
        let _j = store::set_test_jmap_plant(Some(Ok(())));
        let _p = crate::domains::status::set_test_probe(Some(crate::domains::status::ProbeResult {
            state: "issued".into(),
            self_signed: false,
            names: vec!["mail.skip-acme.test".into()],
            expires_at: Some(chrono::Utc::now().timestamp() + 86_400),
            issuer: Some("CN=R3, O=Let's Encrypt".into()),
        }));
        let pem = issue_attached("mail.skip-acme.test").expect("skip ACME");
        assert!(
            crate::domains::status::is_reusable_lets_encrypt("mail.skip-acme.test", &pem.chain_pem),
            "must keep inventory LE PEM, not mint Fake CA"
        );
        assert!(
            !pem.chain_pem.to_ascii_lowercase().contains("fake"),
            "skip-ACME must not replace LE with Fake CA"
        );
        assert_eq!(
            store::test_jmap_plant_calls(),
            1,
            "skip-ACME still plants into Stalwart"
        );
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = k2_core::domains::remove_binding(&conn, "skip-acme.test");
    }

    /// LE-like leaf valid from 90 days before `not_after_unix` (day
    /// granularity: rcgen dates are midnight UTC).
    fn mint_le_like_until(hostname: &str, not_after_unix: i64) -> InstalledPem {
        let mut ca_params =
            CertificateParams::new(vec!["Let's Encrypt R11".to_string()]).expect("ca params");
        let mut ca_dn = DistinguishedName::new();
        ca_dn.push(DnType::OrganizationName, "Let's Encrypt");
        ca_dn.push(DnType::CommonName, "R11");
        ca_params.distinguished_name = ca_dn;
        ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_key = KeyPair::generate().expect("ca key");
        let ca = ca_params.self_signed(&ca_key).expect("ca");
        let ymd = |t: i64| {
            use chrono::Datelike;
            let d = chrono::DateTime::from_timestamp(t, 0).expect("ts").date_naive();
            rcgen::date_time_ymd(d.year(), d.month() as u8, d.day() as u8)
        };
        let mut leaf = CertificateParams::new(vec![hostname.to_string()]).expect("leaf params");
        leaf.not_before = ymd(not_after_unix - 90 * 86_400);
        leaf.not_after = ymd(not_after_unix);
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, hostname.to_string());
        leaf.distinguished_name = dn;
        let leaf_key = KeyPair::generate().expect("leaf key");
        let cert = leaf.signed_by(&leaf_key, &ca, &ca_key).expect("sign");
        InstalledPem {
            hostname: hostname.to_string(),
            chain_pem: format!("{}{}", cert.pem(), ca.pem()),
            key_pem: leaf_key.serialize_pem(),
        }
    }

    fn attach_other(apex: &str, hostname: &str) {
        let _ = k2_core::db::init_for_tests();
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::domains::upsert_binding(&conn, apex, None, false).unwrap();
        k2_core::domains::upsert_name(&conn, hostname, apex, k2_core::domains::ROLE_OTHER).unwrap();
    }

    fn detach(apex: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = k2_core::domains::remove_binding(&conn, apex);
    }

    /// The renewal window: the box store's certificate is reused with 31
    /// days left, re-ordered with 29 days left or after expiry. Manual
    /// runs are recorded in renewal.json.
    #[test]
    fn manual_issue_reuses_outside_window_and_renews_inside_it() {
        let _home = crate::test_support::TempHome::new();
        let _acme_fake = k2_core::test_env::EnvVar::set("K2_ACME_FAKE", "1");
        let _acme_http01 = k2_core::test_env::EnvVar::set("K2_ACME_HTTP01", "1");
        let _acme_dns_wait = k2_core::test_env::EnvVar::set("K2_ACME_DNS_WAIT_SECS", "0");
        let now = chrono::Utc::now().timestamp();
        let day = 86_400;
        for (host, not_after, want_reuse) in [
            ("w31.window.test", now + 32 * day, true),
            ("w29.window.test", now + 29 * day, false),
            ("expired.window.test", now - 2 * day, false),
        ] {
            attach_other("window.test", host);
            let installed = mint_le_like_until(host, not_after);
            store::install(host, &installed.chain_pem, &installed.key_pem).expect("install");
            let pem = issue_attached(host).expect("issue");
            if want_reuse {
                assert_eq!(pem.chain_pem, installed.chain_pem, "{host}: reused, no new order");
            } else {
                assert_ne!(pem.chain_pem, installed.chain_pem, "{host}: must re-order");
                assert!(pem.chain_pem.contains("BEGIN CERTIFICATE"));
                assert_eq!(
                    store::load(host).expect("store").chain_pem,
                    pem.chain_pem,
                    "{host}: the new certificate replaces the old one in the box store"
                );
            }
            let rec = renew::load().names[host].clone();
            assert_eq!(rec.last_trigger.as_deref(), Some("manual"));
            assert_eq!(
                rec.last_result.as_deref(),
                Some(if want_reuse { "planted" } else { "renewed" }),
                "{host}"
            );
            assert_eq!(rec.failures, 0);
        }
        detach("window.test");
    }

    /// A manual issue never runs while another run (the background
    /// renewer) holds the name, and that is not a recorded attempt.
    #[test]
    fn manual_issue_refuses_while_the_name_is_locked() {
        let _home = crate::test_support::TempHome::new();
        let _acme_fake = k2_core::test_env::EnvVar::set("K2_ACME_FAKE", "1");
        let _acme_http01 = k2_core::test_env::EnvVar::set("K2_ACME_HTTP01", "1");
        attach_other("lock.test", "app.lock.test");
        let held = renew::NameLock::try_acquire("app.lock.test").expect("lock");
        let err = issue_attached("app.lock.test").expect_err("busy");
        assert!(err.contains("already in progress"), "{err}");
        assert!(store::load("app.lock.test").is_none(), "nothing ordered while locked");
        assert!(!renew::load().names.contains_key("app.lock.test"), "busy is not an attempt");
        let mut params = std::collections::HashMap::new();
        params.insert("hostname".to_string(), "app.lock.test".to_string());
        let resp = crate::domains::routes::handle_issue(&params);
        assert_eq!(resp.status, "409 Conflict", "{}", resp.body);
        assert!(resp.body.contains("\"busy\""), "{}", resp.body);
        drop(held);
        issue_attached("app.lock.test").expect("free again");
        detach("lock.test");
    }

    #[test]
    fn mail_issue_fails_loud_if_jmap_plant_fails() {
        let _home = crate::test_support::TempHome::new();
        attach_mail("plant-fail.test", "mail.plant-fail.test");
        let _acme_fake = k2_core::test_env::EnvVar::set("K2_ACME_FAKE", "1");
        let _acme_http01 = k2_core::test_env::EnvVar::set("K2_ACME_HTTP01", "1");
        let _acme_dns_wait = k2_core::test_env::EnvVar::set("K2_ACME_DNS_WAIT_SECS", "0");
        let _j = store::set_test_jmap_plant(Some(Err(
            "x:Certificate/set: JMAP error 'invalidProperties': bad PEM".into(),
        )));
        let err = issue_attached("mail.plant-fail.test").expect_err("plant must fail loud");
        assert!(
            err.contains("invalidProperties") || err.contains("x:Certificate/set") || err.contains("bad PEM"),
            "{err}"
        );
        // Recorded: the certificate is in the box store but not in
        // Stalwart, so the renewer retries the plant (after backoff).
        let rec = renew::load().names["mail.plant-fail.test"].clone();
        assert!(rec.plant_pending);
        assert_eq!(rec.failures, 1);
        assert!(rec.next_attempt.is_some());
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = k2_core::domains::remove_binding(&conn, "plant-fail.test");
    }

    #[test]
    fn mail_issue_fails_if_probe_still_self_signed() {
        let _home = crate::test_support::TempHome::new();
        attach_mail("rcgen-probe.test", "mail.rcgen-probe.test");
        let _acme_fake = k2_core::test_env::EnvVar::set("K2_ACME_FAKE", "1");
        let _acme_http01 = k2_core::test_env::EnvVar::set("K2_ACME_HTTP01", "1");
        let _acme_dns_wait = k2_core::test_env::EnvVar::set("K2_ACME_DNS_WAIT_SECS", "0");
        let _j = store::set_test_jmap_plant(Some(Ok(())));
        let _p = crate::domains::status::set_test_probe(Some(crate::domains::status::ProbeResult {
            state: "self-signed".into(),
            self_signed: true,
            names: vec!["localhost".into()],
            expires_at: Some(chrono::Utc::now().timestamp() + 86_400),
            issuer: Some("CN=rcgen self signed".into()),
        }));
        let err = issue_attached("mail.rcgen-probe.test").expect_err("rcgen probe must fail loud");
        assert!(
            err.contains("self-signed") || err.to_ascii_lowercase().contains("rcgen"),
            "{err}"
        );
        assert!(
            err.contains("did not pick up") || err.contains("plant"),
            "{err}"
        );
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = k2_core::domains::remove_binding(&conn, "rcgen-probe.test");
    }

    #[test]
    fn reject_if_self_signed_is_loud() {
        let rcgen = crate::domains::status::ProbeResult {
            state: "self-signed".into(),
            self_signed: true,
            names: vec!["mail.example.com".into()],
            expires_at: None,
            issuer: Some("CN=rcgen self signed".into()),
        };
        let err = crate::domains::status::reject_if_self_signed(&rcgen).expect_err("rcgen");
        assert!(err.contains("self-signed"), "{err}");
        let issued = crate::domains::status::ProbeResult {
            state: "issued".into(),
            self_signed: false,
            names: vec!["mail.example.com".into()],
            expires_at: None,
            issuer: Some("CN=R3, O=Let's Encrypt".into()),
        };
        crate::domains::status::reject_if_self_signed(&issued).expect("issued");
    }

    fn byo_binding() -> DomainBinding {
        DomainBinding {
            apex: "discover-nocode.com".into(),
            zone_id: None,
            dns_write: false,
            created_at: 0,
            status: None,
            nameservers: Vec::new(),
            auto_created: false,
        }
    }

    /// CAL44: the per-name issuer refuses (before any network call) a
    /// non-K2-hosted zone, a zone still pending NS, the apex itself, a
    /// name outside the apex, and k2.dev names.
    #[test]
    fn extra_name_issuer_refuses_before_any_network() {
        let k2_hosted = DomainBinding {
            apex: "example.com".into(),
            zone_id: Some("z1".into()),
            dns_write: true,
            created_at: 0,
            status: Some("active".into()),
            nameservers: Vec::new(),
            auto_created: false,
        };
        check_extra_name_issuable("autoconfig.example.com", &k2_hosted).expect("ok");
        let byo = DomainBinding {
            apex: "example.com".into(),
            ..byo_binding()
        };
        let err = issue_extra_name("autoconfig.example.com", &byo).expect_err("BYO zone");
        assert!(err.contains("not K2-hosted"), "{err}");
        let pending = DomainBinding {
            status: Some(k2_core::domains::ZONE_STATUS_PENDING_NS.into()),
            ..k2_hosted.clone()
        };
        let err = issue_extra_name("mta-sts.example.com", &pending).expect_err("pending NS");
        assert!(err.contains("pending_ns"), "{err}");
        let err = issue_extra_name("example.com", &k2_hosted).expect_err("apex");
        assert!(err.contains("never the apex"), "{err}");
        let err = issue_extra_name("autoconfig.example.org", &k2_hosted).expect_err("outside");
        assert!(err.contains("not a name under"), "{err}");
        let k2dev = DomainBinding {
            apex: "acme.k2.dev".into(),
            ..k2_hosted
        };
        let err = issue_extra_name("autoconfig.acme.k2.dev", &k2dev).expect_err("k2.dev");
        assert!(err.contains(k2_core::hosts::cert_broker_host()), "{err}");
        if k2_core::brand::BRAND_ID == "k2" {
            assert!(err.contains("cert.k2.dev"), "{err}");
        }
    }

    #[test]
    fn cname_hostname_refuses_http01_without_dns_write() {
        let is_cname = k2_core::test_env::EnvVar::set("K2_ACME_HOSTNAME_IS_CNAME", "1");
        let err = select_challenge(&byo_binding(), "mail.discover-nocode.com")
            .expect_err("CNAME must not HTTP-01");
        drop(is_cname);
        assert!(err.contains("CNAME"), "{err}");
        assert!(err.contains("dns_write") || err.contains("DNS-01"), "{err}");
    }

    #[test]
    fn dns_write_still_picks_dns01_when_hostname_is_cname() {
        // Held (with the ONE shared env lock) for the whole test; restored
        // on drop on every return path.
        let _is_cname = k2_core::test_env::EnvVar::set("K2_ACME_HOSTNAME_IS_CNAME", "1");
        let binding = DomainBinding {
            apex: "discover-nocode.com".into(),
            zone_id: Some("z1".into()),
            dns_write: true,
            created_at: 0,
            status: Some("active".into()),
            nameservers: Vec::new(),
            auto_created: false,
        };
        let kind = match select_challenge(&binding, "mail.discover-nocode.com") {
            Ok(k) => k,
            Err(e) => {
                assert!(
                    e.contains("tunnel token") || e.contains("DNS-01"),
                    "dns_write must attempt DNS-01, not HTTP-01: {e}"
                );
                return;
            }
        };
        assert_eq!(kind, ChallengeKind::Dns01);
    }

    fn set_primary(host: &str) {
        let _ = k2_core::db::init_for_tests();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO mail_server (id, status, pinned_version, hostname, updated_at) \
             VALUES (1, 'running', '0.16.25', ?1, 1)",
            [host],
        )
        .expect("mail_server row");
    }

    /// The live bug, through the real issuer path: a second role-`mail` host
    /// (same apex, the worst case for the owner switch) never moves the
    /// default and never touches Stalwart ACME; the primary still does both.
    #[test]
    fn second_mail_host_leaves_the_default_and_the_certificate_owner_alone() {
        use crate::domains::store::fake_tls::{cert, FakeTls, DAY};
        use crate::mail::jmap::DefaultCertificate;
        const PRIMARY: &str = "mail.owner-two.test";
        const SECOND: &str = "mx2.owner-two.test";
        let _home = crate::test_support::TempHome::new();
        let _mail = crate::mail::mail_server_test_lock();
        let _row = crate::mail::MailServerRowCleanup;
        set_primary(PRIMARY);
        attach_mail("owner-two.test", PRIMARY);
        attach_mail("owner-two.test", SECOND);
        let now = chrono::Utc::now().timestamp();
        let fake = std::rc::Rc::new(std::cell::RefCell::new(FakeTls::holding(
            vec![cert("primary-1", PRIMARY, now + 60 * DAY)],
            Some("primary-1"),
        )));
        let _tls = store::set_test_mail_tls(fake.clone());
        let _p = crate::domains::status::set_test_probe(Some(crate::domains::status::ProbeResult {
            state: "issued".into(),
            self_signed: false,
            names: vec![SECOND.into()],
            expires_at: Some(now + 86_400),
            issuer: Some("CN=R11, O=Let's Encrypt".into()),
        }));
        let _ = crate::mail::cert_owner::take_test_after_plant();

        // Issue, then renew (a re-plant through the same path).
        let le = mint_le_like(SECOND);
        store::install(SECOND, &le.chain_pem, &le.key_pem).expect("install");
        fake.borrow_mut().planting = Some((SECOND.into(), now + 80 * DAY));
        issue_attached(SECOND).expect("issue");
        assert_eq!(fake.borrow().calls, vec!["add cert-101", "reload"]);
        fake.borrow_mut().calls.clear();
        fake.borrow_mut().planting = Some((SECOND.into(), now + 90 * DAY));
        issue_attached(SECOND).expect("renew");
        assert_eq!(fake.borrow().calls, vec!["add cert-102", "reload", "destroy cert-101"]);
        assert_eq!(fake.borrow().state(), DefaultCertificate::Present("primary-1".into()));
        assert!(
            crate::mail::cert_owner::take_test_after_plant().is_empty(),
            "a second mail host never switches Stalwart ACME"
        );

        // The primary's renewal still takes the default and the owner switch.
        let le = mint_le_like(PRIMARY);
        store::install(PRIMARY, &le.chain_pem, &le.key_pem).expect("install");
        fake.borrow_mut().calls.clear();
        fake.borrow_mut().planting = Some((PRIMARY.into(), now + 90 * DAY));
        issue_attached(PRIMARY).expect("primary");
        assert_eq!(fake.borrow().calls, vec!["plant-default cert-103", "reload"]);
        assert_eq!(fake.borrow().state(), DefaultCertificate::Present("cert-103".into()));
        assert_eq!(crate::mail::cert_owner::take_test_after_plant(), vec![PRIMARY.to_string()]);

        detach("owner-two.test");
    }

    /// K2-issuer boxes: a successful K2 plant+load of the mail certificate
    /// switches Stalwart ACME to Manual (cert_owner::after_k2_plant); a
    /// failed plant, a plant whose probe is still self-signed, or a
    /// non-mail name never does.
    #[test]
    fn mail_plant_switches_stalwart_acme_to_manual_only_after_success() {
        let _home = crate::test_support::TempHome::new();
        let _mail = crate::mail::mail_server_test_lock();
        let _row = crate::mail::MailServerRowCleanup;
        set_primary("mail.manual-ok.test");
        let issued_probe = |host: &str| crate::domains::status::ProbeResult {
            state: "issued".into(),
            self_signed: false,
            names: vec![host.into()],
            expires_at: Some(chrono::Utc::now().timestamp() + 86_400),
            issuer: Some("CN=R11, O=Let's Encrypt".into()),
        };
        let _ = crate::mail::cert_owner::take_test_after_plant();

        attach_mail("manual-ok.test", "mail.manual-ok.test");
        let le = mint_le_like("mail.manual-ok.test");
        store::install("mail.manual-ok.test", &le.chain_pem, &le.key_pem).expect("install");
        {
            let _j = store::set_test_jmap_plant(Some(Ok(())));
            let _p = crate::domains::status::set_test_probe(Some(issued_probe("mail.manual-ok.test")));
            issue_attached("mail.manual-ok.test").expect("plant");
        }
        assert_eq!(
            crate::mail::cert_owner::take_test_after_plant(),
            vec!["mail.manual-ok.test".to_string()],
            "one Manual switch after the plant"
        );

        // Stalwart refused the plant: no Manual switch.
        {
            let _j = store::set_test_jmap_plant(Some(Err("x:Certificate/set: invalidProperties".into())));
            let _p = crate::domains::status::set_test_probe(Some(issued_probe("mail.manual-ok.test")));
            issue_attached("mail.manual-ok.test").expect_err("plant refused");
        }
        assert!(crate::mail::cert_owner::take_test_after_plant().is_empty());

        // Planted but 443/465 still self-signed: no Manual switch.
        {
            let _j = store::set_test_jmap_plant(Some(Ok(())));
            let _p = crate::domains::status::set_test_probe(Some(crate::domains::status::ProbeResult {
                state: "self-signed".into(),
                self_signed: true,
                names: vec!["localhost".into()],
                expires_at: None,
                issuer: Some("CN=rcgen self signed".into()),
            }));
            issue_attached("mail.manual-ok.test").expect_err("still self-signed");
        }
        assert!(crate::mail::cert_owner::take_test_after_plant().is_empty());

        // A non-mail name never touches Stalwart.
        {
            let _ = k2_core::db::init_for_tests();
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::domains::upsert_name(&conn, "app.manual-ok.test", "manual-ok.test", "other").unwrap();
        }
        let le = mint_le_like("app.manual-ok.test");
        store::install("app.manual-ok.test", &le.chain_pem, &le.key_pem).expect("install");
        issue_attached("app.manual-ok.test").expect("re-use, no plant");
        assert!(crate::mail::cert_owner::take_test_after_plant().is_empty());

        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = k2_core::domains::remove_binding(&conn, "manual-ok.test");
    }

    /// (d) No failure path ever falls back to a self-signed / rcgen
    /// certificate. Ratchet over the production source of every module
    /// that plants or renews mail / domain certificates: a certificate is
    /// only ever minted in `mint_fake_le` (reached only through
    /// `fake_issue`, itself only behind `fake_enabled()` — tests or the
    /// explicit K2_ACME_FAKE knob) or the test helper `test_le_pem`.
    #[test]
    fn no_production_path_mints_a_self_signed_certificate() {
        fn prod(src: &str) -> &str {
            src.split("\n#[cfg(test)]\nmod tests").next().expect("source")
        }
        /// (fn name, body) chunks of a source file.
        fn fns(src: &str) -> Vec<(String, String)> {
            let mut out = Vec::new();
            for chunk in src
                .split("\nfn ")
                .skip(1)
                .chain(src.split("\npub fn ").skip(1))
                .chain(src.split("\npub(crate) fn ").skip(1))
            {
                let name: String =
                    chunk.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                let body = chunk.split("\n}\n").next().unwrap_or(chunk).to_string();
                out.push((name, body));
            }
            out
        }
        let mint = [".self_signed(", "CertificateParams::new", "generate_simple_self_signed"];
        for (file, src) in [
            ("domains/store.rs", include_str!("store.rs")),
            ("domains/renew.rs", include_str!("renew.rs")),
            ("domains/routes.rs", include_str!("routes.rs")),
            ("mail/cert_names.rs", include_str!("../mail/cert_names.rs")),
            ("mail/cert_owner.rs", include_str!("../mail/cert_owner.rs")),
            ("mail/jmap.rs", include_str!("../mail/jmap.rs")),
            ("mail/jmap_registry_wire.rs", include_str!("../mail/jmap_registry_wire.rs")),
            ("mail/routes_server.rs", include_str!("../mail/routes_server.rs")),
            ("mail/supervisor.rs", include_str!("../mail/supervisor.rs")),
        ] {
            for m in mint {
                assert!(!prod(src).contains(m), "{file} production code mints a certificate ({m})");
            }
        }
        let acme = prod(include_str!("acme.rs"));
        let acme_fns = fns(acme);
        for want in ["mint_fake_le", "fake_issue", "issue_with_challenge", "issue_extra_name"] {
            assert!(acme_fns.iter().any(|(n, _)| n == want), "scan must see fn {want}");
        }
        for (name, body) in acme_fns {
            if name == "alpn_challenge_pem" {
                // 0.46.6: the RFC 8737 challenge cert. It is never stored and
                // never a name's served cert: the App TLS door hands it only
                // to the CA's `acme-tls/1` hello while the order runs.
                assert!(!body.contains("store::"), "the TLS-ALPN-01 challenge cert never reaches the store");
                assert!(body.contains("new_acme_identifier"), "only ever the acmeIdentifier challenge cert");
                continue;
            }
            if mint.iter().any(|m| body.contains(m)) {
                assert!(
                    name == "mint_fake_le" || name == "test_le_pem" || name == "test_le_pem_until",
                    "acme.rs fn {name} mints a certificate"
                );
            }
            if name != "mint_fake_le" && body.contains("mint_fake_le(") {
                assert_eq!(name, "fake_issue", "mint_fake_le reached from {name}");
            }
            if name != "fake_issue" && body.contains("fake_issue(") {
                assert!(body.contains("if fake_enabled()"), "fn {name} reaches fake_issue without fake_enabled()");
            }
        }
        assert!(
            acme.contains("#[cfg(test)]\npub(crate) fn test_le_pem"),
            "test_le_pem stays test-only"
        );
        assert!(
            acme.contains("#[cfg(test)]\npub(crate) fn test_le_pem_until"),
            "test_le_pem_until stays test-only"
        );
        let alpn_uses = acme.matches("alpn_challenge_pem(").count();
        assert_eq!(alpn_uses, 2, "alpn_challenge_pem: its definition and the one TLS-ALPN-01 arm");
        assert!(acme.contains("alpn_guard = Some(crate::apps::tls_door::Challenge::register(hostname, ck));"));
    }
}

#[cfg(test)]
#[path = "acme_pebble_tests.rs"]
mod pebble_tests;

/// 0.46.6: custom App names (prd-app-custom-domains-v1 §6/§7, CD-A10).
#[cfg(test)]
mod app_name_tests {
    use super::*;
    use crate::apps::custom_domains::test_util::runtime_app;

    fn bind(host: &str, state: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::domains::upsert_binding(&conn, "example.com", None, false).unwrap();
        k2_core::domains::upsert_name(&conn, host, "example.com", "app:jobs").unwrap();
        k2_core::domains::set_app_state(&conn, host, state, None).unwrap();
    }

    /// RFC 8737: the challenge cert names the host only and carries the
    /// critical id-pe-acmeIdentifier (1.3.6.1.5.5.7.1.31) = OCTET STRING of
    /// the key authorization's SHA-256.
    #[test]
    fn the_alpn_challenge_cert_carries_the_acme_identifier() {
        let digest = [7u8; 32];
        let (chain, key) = alpn_challenge_pem("app.example.com", &digest).unwrap();
        assert!(key.contains("PRIVATE KEY"));
        let der = rustls_pemfile::certs(&mut chain.as_bytes()).next().unwrap().unwrap();
        let (_, cert) = x509_parser::parse_x509_certificate(der.as_ref()).unwrap();
        let ext = cert
            .extensions()
            .iter()
            .find(|e| e.oid.to_id_string() == "1.3.6.1.5.5.7.1.31")
            .expect("acmeIdentifier extension");
        assert!(ext.critical, "RFC 8737 §3: critical");
        assert_eq!(ext.value, &[&[0x04u8, 32][..], &digest[..]].concat()[..], "OCTET STRING of the digest");
        let sans: Vec<String> = cert
            .subject_alternative_name()
            .unwrap()
            .unwrap()
            .value
            .general_names
            .iter()
            .map(|n| format!("{n:?}"))
            .collect();
        assert_eq!(sans.len(), 1);
        assert!(sans[0].contains("app.example.com"));
        // The door can serve it.
        crate::apps::tls_door::certified_key(&chain, &key).unwrap();
    }

    /// PRD test 4: TXT missing (`waiting_dns`, `verifying`, `failing`) →
    /// no ACME order is ever made (the order spy doesn't move).
    #[test]
    fn no_order_before_the_proof() {
        let _db = k2_core::db::scoped_for_test();
        let _home = crate::test_support::TempHome::new();
        runtime_app("ws-a", "jobs");
        for state in [k2_core::domains::STATE_WAITING_DNS, k2_core::domains::STATE_VERIFYING, k2_core::domains::STATE_FAILING] {
            bind("app.example.com", state);
            let before = ORDERS.load(std::sync::atomic::Ordering::SeqCst);
            match issue_attached_core("app.example.com") {
                Err(renew::IssueError::NotQualified(why)) => assert!(why.contains("not proven yet"), "{why}"),
                other => panic!("{state}: expected NotQualified, got {other:?}"),
            }
            assert_eq!(ORDERS.load(std::sync::atomic::Ordering::SeqCst), before, "{state}: no order");
        }
        // Proven: the order is made (fake CA under test) and the cert stored.
        bind("app.example.com", k2_core::domains::STATE_ISSUING);
        let _http = k2_core::test_env::EnvVar::set("K2_ACME_HTTP01", "1");
        let before = ORDERS.load(std::sync::atomic::Ordering::SeqCst);
        let issued = issue_attached_core("app.example.com").expect("issuing → ordered");
        assert!(issued.ordered);
        assert_eq!(ORDERS.load(std::sync::atomic::Ordering::SeqCst), before + 1);
        assert!(crate::domains::store::load("app.example.com").is_some());
    }

    /// The renewer (CD-A18) never renews a failing or unproven App name.
    #[test]
    fn the_renewer_skips_unproven_and_failing_app_names() {
        let _db = k2_core::db::scoped_for_test();
        runtime_app("ws-a", "jobs");
        let binding = {
            bind("app.example.com", k2_core::domains::STATE_FAILING);
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::domains::get_binding(&conn, "example.com").unwrap()
        };
        let row = renew::AttachedRow { hostname: "app.example.com".into(), role: "app:jobs".into(), binding };
        assert!(renew::qualifies(&row).unwrap_err().contains("not proven yet"));
        bind("app.example.com", k2_core::domains::STATE_LIVE);
        assert_eq!(renew::qualifies(&row), Ok(()));
        // Other roles are unchanged.
        let mail = renew::AttachedRow { hostname: "mail.example.com".into(), role: "mail".into(), binding: row.binding.clone() };
        assert_eq!(renew::qualifies(&mail), Ok(()));
    }

    /// §7's order for App names: DNS-01 on a K2-hosted zone, else
    /// TLS-ALPN-01 through the door (only while front443 + door serve),
    /// else HTTP-01 on :80.
    #[test]
    fn app_names_pick_dns01_then_the_door_then_http01() {
        let byo = DomainBinding {
            apex: "example.com".into(),
            zone_id: None,
            dns_write: false,
            created_at: 0,
            status: None,
            nameservers: vec![],
            auto_created: false,
        };
        // No front443 in tests: TLS-ALPN isn't offered; HTTP-01 when forced.
        let _http = k2_core::test_env::EnvVar::set("K2_ACME_HTTP01", "1");
        assert_eq!(select_app_challenge(&byo, "app.example.com"), Ok(ChallengeKind::Http01));
        drop(_http);
        let _no = k2_core::test_env::EnvVar::set("K2_ACME_HTTP01", "0");
        if !port_seems_free(80) {
            let e = select_app_challenge(&byo, "app.example.com").unwrap_err();
            assert!(e.contains(&format!("{} front enable", k2_core::brand::CLI_NAME)), "{e}");
        }
        // A K2-hosted zone that is still pending_ns never uses DNS-01.
        let pending = DomainBinding { dns_write: true, zone_id: Some("z".into()), status: Some("pending_ns".into()), ..byo.clone() };
        assert_ne!(select_app_challenge(&pending, "app.example.com"), Ok(ChallengeKind::Dns01));
    }
}
