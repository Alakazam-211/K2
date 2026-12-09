//! Certificates for this box's names in zones other than k2.dev
//! (multi-zone A3).
//!
//! One certificate per zone. The k2.dev name keeps its own path, exactly
//! as before ([`super::tls::load_or_provision_cert`], `tunnel-cert.pem`).
//! Every other zone in the names list ([`super::names`]) gets its own
//! certificate for the box's name there and the wildcard under it
//! (`alice.partner.example`, `*.alice.partner.example`), with the common
//! name the zone's name.
//!
//! **The key never leaves the box.** Every zone's CSR is signed by the same
//! box key as the k2.dev one ([`super::tls::load_or_generate_keypair`],
//! `tunnel-key.pem`, 0600). What goes out is the CSR; what comes back is a
//! certificate chain only. A chain is taken only when:
//! - nothing in it is a private key (an answer carrying a key is refused,
//!   whatever else it holds);
//! - its leaf carries the box key's public key;
//! - its leaf's names are exactly the zone's names: all of them, nothing
//!   else;
//! - it is in date now.
//!
//! Installed chains live in `tunnel-zone-certs/<zone>.pem` in the K2 home
//! (the folder 0700, each chain 0644: a certificate is public). Nothing
//! here logs a key, a CSR or a token.
//!
//! **Two broker paths** ([`CertPath`]). A zone that is one of OUR platform
//! zones (`hosts::is_platform_zone`: k2.dev, k5.dev) but not the box's own
//! (the legacy certificate's, [`is_legacy_cert_zone`]) takes the legacy
//! pair request with `zone` set: `{csr, subdomain, token, zone}`, the CSR
//! exactly `<label>.<zone>` and `*.<label>.<zone>`, no `names` (the broker
//! refuses a platform zone on the label-zone path). Every other zone takes
//! the label-zone request (`names`, `namesVersion`; [`super::zone_broker`]).
//! Both are stored, served and renewed here the same way, per zone. A brand
//! that isn't ours has no platform zones, so all its zones are label zones.
//!
//! **The switch.** A zone certificate is made, taken or served only while
//! the names switch is on ([`super::names::Mode::On`]) and the zone is in
//! the box's active list. Off and shadow: nothing here runs, and the box
//! serves its k2.dev certificate as before.

use std::fs;
use std::path::PathBuf;

use rcgen::KeyPair;

use super::config::TunnelConfig;
use super::names::{self, Mode, NameEntry, Names};

/// The folder in the K2 home holding one chain per zone.
pub const DIR: &str = "tunnel-zone-certs";

/// Most certificates a chain may hold (the leaf and its intermediates).
pub const MAX_CHAIN: usize = 4;

/// Why a zone certificate was not made, taken or served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneCertError {
    /// The names switch is off (or shadow): zone certificates are not used.
    SwitchOff,
    /// No active names list is held.
    NoNames,
    /// The zone is not one of the box's zones.
    ZoneNotListed(String),
    /// The zone is k2.dev, which keeps its own certificate path.
    PlatformZone(String),
    /// The list's name for the zone is not a lowercase DNS label under a
    /// plain zone name, so it never goes into a CN or SAN.
    BadName(String),
    /// The chain holds more certificates than [`MAX_CHAIN`].
    ChainTooLong(usize),
    /// The answer carried a private key. Never taken.
    KeyInAnswer,
    /// Not a certificate chain that parses.
    BadChain(String),
    /// The leaf does not carry this box's public key.
    KeyMismatch,
    /// The leaf leaves out names the zone needs.
    NamesNotCovered(Vec<String>),
    /// The leaf names names that are not the zone's.
    ExtraNames(Vec<String>),
    /// The leaf is not valid now.
    NotInDate,
    /// The box key could not be read or made.
    Key(String),
    /// The chain could not be written.
    Store(String),
}

impl ZoneCertError {
    /// The code a route answers with.
    pub fn code(&self) -> &'static str {
        match self {
            ZoneCertError::SwitchOff => "names_switch_off",
            ZoneCertError::NoNames => "no_names",
            ZoneCertError::ZoneNotListed(_) => "zone_not_listed",
            ZoneCertError::PlatformZone(_) => "platform_zone",
            ZoneCertError::BadName(_) => "bad_zone_name",
            ZoneCertError::ChainTooLong(_) => "chain_too_long",
            ZoneCertError::KeyInAnswer => "key_in_answer",
            ZoneCertError::BadChain(_) => "bad_chain",
            ZoneCertError::KeyMismatch => "key_mismatch",
            ZoneCertError::NamesNotCovered(_) => "names_not_covered",
            ZoneCertError::ExtraNames(_) => "extra_names",
            ZoneCertError::NotInDate => "not_in_date",
            ZoneCertError::Key(_) => "box_key",
            ZoneCertError::Store(_) => "store",
        }
    }

    /// True for a refusal by the box's state (the switch, the list); false
    /// for a bad chain or a local failure.
    pub fn is_state(&self) -> bool {
        matches!(
            self,
            ZoneCertError::SwitchOff
                | ZoneCertError::NoNames
                | ZoneCertError::ZoneNotListed(_)
                | ZoneCertError::PlatformZone(_)
                | ZoneCertError::BadName(_)
        )
    }
}

impl std::fmt::Display for ZoneCertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZoneCertError::SwitchOff => {
                write!(f, "the names switch is off on this box; zone certificates are not used")
            }
            ZoneCertError::NoNames => write!(f, "this box holds no names list yet"),
            ZoneCertError::ZoneNotListed(z) => write!(f, "{z} is not one of this box's zones"),
            ZoneCertError::PlatformZone(z) => {
                write!(f, "{z} keeps its own certificate path; nothing to do here")
            }
            ZoneCertError::KeyInAnswer => write!(
                f,
                "the answer carries a private key; refused (the key is made and kept on this box)"
            ),
            ZoneCertError::BadName(n) => write!(
                f,
                "{n:?} is not one lowercase DNS label under a plain zone name; no certificate is made for it"
            ),
            ZoneCertError::ChainTooLong(n) => {
                write!(f, "the chain holds {n} certificates (at most {MAX_CHAIN})")
            }
            ZoneCertError::BadChain(d) => write!(f, "not a certificate chain: {d}"),
            ZoneCertError::KeyMismatch => {
                write!(f, "the certificate is not for this box's key; refused")
            }
            ZoneCertError::NamesNotCovered(n) => {
                write!(f, "the certificate leaves out {}", n.join(", "))
            }
            ZoneCertError::ExtraNames(n) => write!(
                f,
                "the certificate names {}, which are not this zone's names",
                n.join(", ")
            ),
            ZoneCertError::NotInDate => write!(f, "the certificate is not valid now"),
            ZoneCertError::Key(d) => write!(f, "the box key: {d}"),
            ZoneCertError::Store(d) => write!(f, "could not install the certificate: {d}"),
        }
    }
}

/// One zone the box takes a certificate for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneTarget {
    /// The zone apex (`partner.example`).
    pub zone: String,
    /// The box's name there, the common name (`alice.partner.example`).
    pub primary: String,
    /// Every name the certificate covers, the primary first.
    pub names: Vec<String>,
}

impl ZoneTarget {
    /// The box's label in the zone: the primary name less `.<zone>`.
    pub fn label(&self) -> Option<&str> {
        self.primary.strip_suffix(self.zone.as_str()).and_then(|l| l.strip_suffix('.'))
    }

    /// Whether this zone is one of OUR platform zones
    /// (`hosts::is_platform_zone`), so its certificate takes the legacy pair
    /// request with `zone` set ([`CertPath::PlatformPair`]), never the
    /// label-zone request. A target is never the box's own platform zone
    /// (that one is the legacy certificate's), so any target in a platform
    /// zone is a pair. Never in a brand that isn't ours.
    pub fn is_platform_pair(&self) -> bool {
        crate::hosts::is_platform_zone(&self.zone)
    }

    /// The `zone` the broker request names: this zone for a platform pair,
    /// none for a label zone (which names its `names` instead).
    pub fn broker_zone(&self) -> Option<&str> {
        self.is_platform_pair().then_some(self.zone.as_str())
    }
}

/// Which broker request a zone's certificate takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertPath {
    /// The box's own platform zone: the legacy tunnel certificate
    /// (`tunnel-cert.pem`, [`super::cert_broker::provision_via_broker`]).
    Legacy,
    /// Another of our platform zones: the legacy pair request with `zone`
    /// set, stored per zone here.
    PlatformPair,
    /// Any other zone: the label-zone request (`names`, `namesVersion`).
    Label,
}

impl CertPath {
    pub fn as_str(&self) -> &'static str {
        match self {
            CertPath::Legacy => "legacy",
            CertPath::PlatformPair => "platform pair",
            CertPath::Label => "label zone",
        }
    }
}

/// [`CertPath`] for `zone` on the box holding `names`.
pub fn cert_path_in(names: Option<&Names>, zone: &str) -> CertPath {
    if is_legacy_cert_zone(names, zone) {
        CertPath::Legacy
    } else if crate::hosts::is_platform_zone(zone) {
        CertPath::PlatformPair
    } else {
        CertPath::Label
    }
}

/// The names a zone's certificate covers: the box's name there and the
/// wildcard under it, in that order.
pub fn zone_names(entry: &NameEntry) -> Vec<String> {
    vec![entry.fqdn.clone(), format!("*.{}", entry.fqdn)]
}

/// Whether an entry's names may go into a CN and SANs: the zone a plain
/// lowercase hostname, and the box's name there exactly one more label:
/// 1 to 63 of `a-z`, `0-9` and `-`, not starting or ending with `-`; so no
/// wildcard, no dot, no upper case.
pub fn check_entry(entry: &NameEntry) -> Result<(), ZoneCertError> {
    let bad = || ZoneCertError::BadName(entry.fqdn.clone());
    if chain_path(&entry.zone).is_none() {
        return Err(bad());
    }
    let label = entry
        .fqdn
        .strip_suffix(entry.zone.as_str())
        .and_then(|l| l.strip_suffix('.'))
        .ok_or_else(bad)?;
    let ok = (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(bad())
    }
}

/// [`ZoneTarget`] for an entry.
pub fn target_of(entry: &NameEntry) -> ZoneTarget {
    ZoneTarget {
        zone: entry.zone.clone(),
        primary: entry.fqdn.clone(),
        names: zone_names(entry),
    }
}

/// Whether `zone` is the one the legacy tunnel certificate covers for the
/// box holding `names`: its own platform zone
/// ([`names::box_platform_zone_in`]: the list's primary zone when it is one
/// of ours, so a K5 box's kept k2.dev name is covered there; else the
/// build's). Never in a brand that isn't ours.
pub fn is_legacy_cert_zone(names: Option<&Names>, zone: &str) -> bool {
    names::box_platform_zone_in(names) == Some(zone)
}

/// The zones that take a certificate here: every entry of an active list
/// but the one the legacy certificate covers ([`is_legacy_cert_zone`]), in
/// list order, while the switch is on. Empty otherwise.
pub fn targets_in(mode: Mode, names: Option<&Names>) -> Vec<ZoneTarget> {
    match (mode, names) {
        (Mode::On, Some(n)) => n
            .entries
            .iter()
            .filter(|e| !is_legacy_cert_zone(Some(n), &e.zone))
            .filter(|e| match check_entry(e) {
                Ok(()) => true,
                Err(err) => {
                    crate::log_debug!("[tunnel/zone-certs] {}: {err}", e.zone);
                    false
                }
            })
            .map(target_of)
            .collect(),
        _ => Vec::new(),
    }
}

/// [`ZoneTarget`] for `zone`, or why the box takes no certificate for it.
pub fn target_in(mode: Mode, names: Option<&Names>, zone: &str) -> Result<ZoneTarget, ZoneCertError> {
    let zone = zone.trim().trim_end_matches('.').to_ascii_lowercase();
    if mode != Mode::On {
        return Err(ZoneCertError::SwitchOff);
    }
    let n = names.ok_or(ZoneCertError::NoNames)?;
    if is_legacy_cert_zone(Some(n), &zone) {
        return Err(ZoneCertError::PlatformZone(zone));
    }
    let entry = n
        .entries
        .iter()
        .find(|e| e.zone == zone)
        .ok_or(ZoneCertError::ZoneNotListed(zone))?;
    check_entry(entry)?;
    Ok(target_of(entry))
}

/// [`target_in`] for `cfg`'s token: the stored list is loaded first, as
/// the relay refresh does, so the answer holds from the daemon's start.
pub fn target(cfg: &TunnelConfig, zone: &str) -> Result<ZoneTarget, ZoneCertError> {
    names::sync(cfg);
    target_in(names::mode_for(cfg), names::current().as_ref(), zone)
}

/// Load the stored names for `cfg`'s token if not loaded yet (the listener
/// can start before the first relay refresh).
pub fn sync_names(cfg: &TunnelConfig) {
    names::sync(cfg);
}

/// Whether the box needs its platform certificate (the legacy tunnel
/// certificate, `<label>.<box zone>`): always in our brands, unless the
/// switch is on with an active list that has no name in the box's platform
/// zone ([`names::box_platform_zone_in`]: a K5 box's kept k2.dev list has
/// one, so it keeps its k2.dev certificate; a partner zone's box has none),
/// and never in a brand that isn't ours, which has no platform zone
/// (`hosts::PLATFORM_ZONE` none). Such a box serves only its zone
/// certificates and never asks the legacy certificate path.
pub fn needs_platform_cert_in(mode: Mode, names: Option<&Names>) -> bool {
    needs_platform_cert_with(names::box_platform_zone_in(names), mode, names)
}

/// [`needs_platform_cert_in`] with the platform zone given.
fn needs_platform_cert_with(platform: Option<&str>, mode: Mode, names: Option<&Names>) -> bool {
    let Some(platform) = platform else {
        return false;
    };
    match (mode, names) {
        (Mode::On, Some(n)) => n.entries.iter().any(|e| e.zone == platform),
        _ => true,
    }
}

/// A PEM CSR for `target`, signed by the box key: common name the zone's
/// name, SANs its names. Only the CSR leaves this function.
pub fn csr_with(target: &ZoneTarget, key_pair: &KeyPair) -> Result<String, ZoneCertError> {
    let params = super::tls::csr_params_for(&target.primary, &target.names)
        .map_err(ZoneCertError::BadChain)?;
    let csr = params
        .serialize_request(key_pair)
        .map_err(|e| ZoneCertError::Key(format!("sign the CSR: {e}")))?;
    csr.pem()
        .map_err(|e| ZoneCertError::Key(format!("encode the CSR: {e}")))
}

/// [`csr_with`] the box key (made on first use, kept 0600).
pub fn csr(target: &ZoneTarget) -> Result<String, ZoneCertError> {
    let key = super::tls::load_or_generate_keypair().map_err(ZoneCertError::Key)?;
    csr_with(target, &key)
}

/// True when `text` holds a private key in any PEM form (PKCS#8, SEC1,
/// PKCS#1, encrypted). Read as text, so a key inside JSON is found too.
pub fn holds_private_key(text: &str) -> bool {
    if text.contains("PRIVATE KEY-----") {
        return true;
    }
    rustls_pemfile::read_all(&mut text.as_bytes()).any(|item| {
        matches!(
            item,
            Ok(rustls_pemfile::Item::Pkcs1Key(_)
                | rustls_pemfile::Item::Pkcs8Key(_)
                | rustls_pemfile::Item::Sec1Key(_))
        )
    })
}

/// What a checked chain holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The leaf's DNS names, lowercased, in its order.
    pub names: Vec<String>,
    /// The leaf's `notBefore` and `notAfter` (Unix seconds).
    pub not_before: i64,
    pub not_after: i64,
}

/// Check `chain_pem` for `target` against the box key `key_pair` at
/// `now_unix`. See the module comment for the rules.
pub fn check_chain(
    target: &ZoneTarget,
    chain_pem: &str,
    key_pair: &KeyPair,
    now_unix: i64,
) -> Result<Checked, ZoneCertError> {
    if holds_private_key(chain_pem) {
        return Err(ZoneCertError::KeyInAnswer);
    }
    let certs = rustls_pemfile::certs(&mut chain_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ZoneCertError::BadChain(format!("certificate PEM: {e}")))?;
    if certs.len() > MAX_CHAIN {
        return Err(ZoneCertError::ChainTooLong(certs.len()));
    }
    let leaf_der = certs
        .first()
        .ok_or_else(|| ZoneCertError::BadChain("no certificate in the PEM".to_string()))?;
    let (_, leaf) = x509_parser::parse_x509_certificate(leaf_der.as_ref())
        .map_err(|e| ZoneCertError::BadChain(format!("leaf: {e}")))?;
    if leaf.public_key().subject_public_key.data.as_ref() != key_pair.public_key_raw() {
        return Err(ZoneCertError::KeyMismatch);
    }
    let leaf_names: Vec<String> = match leaf.subject_alternative_name() {
        Ok(Some(san)) => san
            .value
            .general_names
            .iter()
            .filter_map(|n| match n {
                x509_parser::extensions::GeneralName::DNSName(d) => Some(d.to_ascii_lowercase()),
                _ => None,
            })
            .collect(),
        Ok(None) => Vec::new(),
        Err(e) => return Err(ZoneCertError::BadChain(format!("leaf names: {e}"))),
    };
    let left_out: Vec<String> = target
        .names
        .iter()
        .filter(|n| !leaf_names.contains(n))
        .cloned()
        .collect();
    if !left_out.is_empty() {
        return Err(ZoneCertError::NamesNotCovered(left_out));
    }
    let extra: Vec<String> = leaf_names
        .iter()
        .filter(|n| !target.names.contains(n))
        .cloned()
        .collect();
    if !extra.is_empty() {
        return Err(ZoneCertError::ExtraNames(extra));
    }
    let not_before = leaf.validity().not_before.timestamp();
    let not_after = leaf.validity().not_after.timestamp();
    if now_unix < not_before || now_unix >= not_after {
        return Err(ZoneCertError::NotInDate);
    }
    Ok(Checked { names: leaf_names, not_before, not_after })
}

/// The installed chain's path for `zone`. `None` for a zone that is not a
/// plain hostname (never a path).
pub fn chain_path(zone: &str) -> Option<PathBuf> {
    let plain = zone.contains('.')
        && !zone.bytes().any(|b| b.is_ascii_uppercase())
        && zone.parse::<std::net::IpAddr>().is_err()
        && super::relay_list::valid_host(zone);
    plain.then(|| crate::paths::k2_home().join(DIR).join(format!("{zone}.pem")))
}

/// Check `chain_pem` for `target` against the box key now, then install it
/// (tmp + rename; the folder 0700, the chain 0644).
pub fn import(target: &ZoneTarget, chain_pem: &str) -> Result<Checked, ZoneCertError> {
    let key = super::tls::load_or_generate_keypair().map_err(ZoneCertError::Key)?;
    let checked = check_chain(target, chain_pem, &key, super::cert_broker::now_unix())?;
    install(&target.zone, chain_pem)?;
    crate::log_debug!(
        "[tunnel/zone-certs] installed the certificate for {} ({})",
        target.zone,
        checked.names.join(", ")
    );
    Ok(checked)
}

pub(crate) fn install(zone: &str, chain_pem: &str) -> Result<(), ZoneCertError> {
    let dest = chain_path(zone).ok_or_else(|| ZoneCertError::Store(format!("{zone:?} is not a zone name")))?;
    let dir = dest.parent().ok_or_else(|| ZoneCertError::Store("no folder".to_string()))?;
    fs::create_dir_all(dir).map_err(|e| ZoneCertError::Store(format!("mkdir {}: {e}", dir.display())))?;
    set_mode(dir, 0o700)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".{zone}.pem.tmp.{}.{nanos}", std::process::id()));
    fs::write(&tmp, chain_pem.as_bytes())
        .map_err(|e| ZoneCertError::Store(format!("write {}: {e}", tmp.display())))?;
    if let Err(e) = set_mode(&tmp, 0o644) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, &dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ZoneCertError::Store(format!("rename into place {}: {e}", dest.display()))
    })
}

#[cfg(unix)]
fn set_mode(p: &std::path::Path, mode: u32) -> Result<(), ZoneCertError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(mode))
        .map_err(|e| ZoneCertError::Store(format!("chmod {mode:o} {}: {e}", p.display())))
}

#[cfg(not(unix))]
fn set_mode(_p: &std::path::Path, _mode: u32) -> Result<(), ZoneCertError> {
    Ok(())
}

/// The installed chain for `zone`, if any.
pub fn installed(zone: &str) -> Option<String> {
    fs::read_to_string(chain_path(zone)?).ok()
}

/// The installed chain for `target` when it still passes [`check_chain`]
/// against the box key now (a chain that fails is left on disk, logged,
/// and not served).
pub fn installed_checked(target: &ZoneTarget, key_pair: &KeyPair) -> Option<(String, Checked)> {
    let chain = installed(&target.zone)?;
    match check_chain(target, &chain, key_pair, super::cert_broker::now_unix()) {
        Ok(c) => Some((chain, c)),
        Err(e) => {
            crate::log_debug!(
                "[tunnel/zone-certs] the installed certificate for {} is not served: {e}",
                target.zone
            );
            None
        }
    }
}

/// Remove the installed chain for `zone` (the box key stays). Idempotent.
pub fn remove(zone: &str) {
    if let Some(p) = chain_path(zone) {
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::test_support::with_temp_home;
    use rcgen::{CertificateParams, DnType};

    const P: &str = crate::hosts::PRIMARY_ZONE;

    fn entry(zone: &str, fqdn: &str) -> NameEntry {
        NameEntry { zone: zone.into(), fqdn: fqdn.into(), features: vec!["e2e".into()], turn: None }
    }

    fn list(entries: Vec<NameEntry>, primary: &str) -> Names {
        Names { version: 3, primary_zone: primary.into(), entries }
    }

    fn two_zones() -> Names {
        list(
            vec![entry("partner.example", "alice.partner.example"), entry(P, &format!("alice.{P}"))],
            "partner.example",
        )
    }

    fn partner() -> ZoneTarget {
        target_of(&entry("partner.example", "alice.partner.example"))
    }

    /// A chain for `names`, its leaf signed by a test CA over `leaf_key`'s
    /// public key, valid from `from` to `to` days around now.
    fn chain_for(names: &[&str], leaf_key: &KeyPair, from: i64, to: i64) -> String {
        let ca_key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.distinguished_name.push(DnType::CommonName, "Acme Test CA");
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let mut leaf = CertificateParams::new(names.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
        let now = time::OffsetDateTime::now_utc();
        leaf.not_before = now + time::Duration::days(from);
        leaf.not_after = now + time::Duration::days(to);
        let leaf = leaf.signed_by(leaf_key, &ca, &ca_key).unwrap();
        format!("{}{}", leaf.pem(), ca.pem())
    }

    #[test]
    fn zone_names_are_the_name_and_the_wildcard_primary_first() {
        let t = partner();
        assert_eq!(t.primary, "alice.partner.example");
        assert_eq!(t.names, vec!["alice.partner.example", "*.alice.partner.example"]);
    }

    /// Off or shadow: no zone takes a certificate, whatever the list says.
    /// On: every zone but the platform's, in list order.
    #[test]
    fn targets_follow_the_switch_and_leave_the_platform_zone_alone() {
        let n = two_zones();
        assert!(targets_in(Mode::Off, Some(&n)).is_empty());
        assert!(targets_in(Mode::Shadow, Some(&n)).is_empty());
        assert!(targets_in(Mode::On, None).is_empty());
        assert_eq!(targets_in(Mode::On, Some(&n)), vec![partner()]);
        assert_eq!(target_in(Mode::Off, Some(&n), "partner.example"), Err(ZoneCertError::SwitchOff));
        assert_eq!(target_in(Mode::Shadow, Some(&n), "partner.example"), Err(ZoneCertError::SwitchOff));
        assert_eq!(target_in(Mode::On, None, "partner.example"), Err(ZoneCertError::NoNames));
        assert_eq!(target_in(Mode::On, Some(&n), P), Err(ZoneCertError::PlatformZone(P.into())));
        assert_eq!(
            target_in(Mode::On, Some(&n), "globex.example"),
            Err(ZoneCertError::ZoneNotListed("globex.example".into()))
        );
        assert_eq!(target_in(Mode::On, Some(&n), " Partner.Example. "), Ok(partner()));
    }

    /// The k2.dev certificate stays unless the box is on with a list that
    /// has no k2.dev name (a partner box).
    #[test]
    fn the_platform_cert_is_needed_unless_a_partner_list_has_no_platform_name() {
        let both = two_zones();
        let partner_only = list(vec![entry("partner.example", "alice.partner.example")], "partner.example");
        assert!(needs_platform_cert_in(Mode::Off, Some(&partner_only)));
        assert!(needs_platform_cert_in(Mode::Shadow, Some(&partner_only)));
        assert!(needs_platform_cert_in(Mode::On, None));
        assert!(needs_platform_cert_in(Mode::On, Some(&both)));
        assert!(!needs_platform_cert_in(Mode::On, Some(&partner_only)));
    }

    /// A brand with no platform zone (one that isn't ours) never needs the
    /// legacy certificate, whatever the switch and the list say; with one,
    /// the rule above. The compiled rule follows the brand: under
    /// `K2_BRAND_DIR=brand/xy` this is an xy box that never asks the
    /// legacy certificate path.
    #[test]
    fn brand_rule_a_box_with_no_platform_zone_never_needs_the_legacy_cert() {
        let k2 = list(vec![entry("k2.dev", "alice.k2.dev")], "k2.dev");
        let own = list(vec![entry("box.desk.example.invalid", "alice.box.desk.example.invalid")], "box.desk.example.invalid");
        for mode in [Mode::Off, Mode::Shadow, Mode::On] {
            for names in [None, Some(&k2), Some(&own)] {
                assert!(!needs_platform_cert_with(None, mode, names), "{mode:?} {names:?}");
            }
        }
        assert!(needs_platform_cert_with(Some("k2.dev"), Mode::Off, None));
        assert!(needs_platform_cert_with(Some("k2.dev"), Mode::On, Some(&k2)));
        assert!(!needs_platform_cert_with(Some("k2.dev"), Mode::On, Some(&own)));
        let ours = crate::brand::IS_OURS;
        assert_eq!(crate::hosts::PLATFORM_ZONE.is_some(), ours);
        // The build's own platform zone's list (k2.dev in brand k2, k5.dev
        // in brand k5); a brand with none, k2.dev's.
        let pz = crate::hosts::PLATFORM_ZONE.unwrap_or("k2.dev");
        let plat = list(vec![entry(pz, &format!("alice.{pz}"))], pz);
        for mode in [Mode::Off, Mode::Shadow, Mode::On] {
            assert_eq!(needs_platform_cert_in(mode, None), ours, "{mode:?}: no list");
            assert_eq!(needs_platform_cert_in(mode, Some(&plat)), ours, "{mode:?}: a {pz} list");
        }
        if crate::brand::BRAND_ID == "k5" {
            // A k5 box needs its k5.dev certificate; a k2.dev list is a K5 box
            // that kept its k2.dev names, which needs its (k2.dev) one too.
            assert!(needs_platform_cert_in(Mode::On, Some(&plat)));
            assert!(needs_platform_cert_in(Mode::On, Some(&k2)));
        }
    }

    /// The legacy certificate covers the BOX's platform zone: the list's
    /// primary zone when it is one of ours (a K5 box that kept its k2.dev
    /// names keeps a k2.dev certificate), else the build's. That zone's entry
    /// takes no zone certificate (the legacy one serves it) and the box
    /// needs the legacy one; every other entry, our other zone's too, takes
    /// its own. A partner's zone is never the legacy one's.
    #[test]
    fn brand_rule_the_legacy_certificate_covers_the_box_s_own_zone() {
        let mut entries: Vec<NameEntry> =
            crate::hosts::BOX_NAME_ZONES.iter().map(|z| entry(z, &format!("alice.{z}"))).collect();
        entries.push(entry("partner.example", "alice.partner.example"));
        let mut primaries: Vec<&str> = crate::hosts::BOX_NAME_ZONES.to_vec();
        primaries.push("partner.example");
        for primary in primaries {
            let n = list(entries.clone(), primary);
            let ours = crate::hosts::is_platform_zone(primary);
            let legacy = if ours { Some(primary) } else { crate::hosts::PLATFORM_ZONE };
            assert_eq!(names::box_platform_zone_in(Some(&n)), legacy, "{primary}");
            let zones: Vec<String> = targets_in(Mode::On, Some(&n)).into_iter().map(|t| t.zone).collect();
            let want: Vec<String> =
                n.entries.iter().map(|e| e.zone.clone()).filter(|z| Some(z.as_str()) != legacy).collect();
            assert_eq!(zones, want, "{primary}");
            for e in &n.entries {
                let is_legacy = Some(e.zone.as_str()) == legacy;
                assert_eq!(is_legacy_cert_zone(Some(&n), &e.zone), is_legacy, "{primary} {}", e.zone);
                assert_eq!(
                    matches!(target_in(Mode::On, Some(&n), &e.zone), Err(ZoneCertError::PlatformZone(_))),
                    is_legacy,
                    "{primary} {}",
                    e.zone
                );
            }
            assert_eq!(needs_platform_cert_in(Mode::On, Some(&n)), legacy.is_some(), "{primary}");
            assert!(!is_legacy_cert_zone(Some(&n), "partner.example"));
        }
        if crate::brand::BRAND_ID == "k5" {
            // The upgraded box: a K5 build whose names are all under k2.dev.
            let n = list(vec![entry("k2.dev", "alice.k2.dev")], "k2.dev");
            assert!(needs_platform_cert_in(Mode::On, Some(&n)), "its k2.dev certificate is the legacy one");
            assert!(targets_in(Mode::On, Some(&n)).is_empty(), "no zone certificate besides it");
            assert!(is_legacy_cert_zone(Some(&n), "k2.dev"));
            // A k5.dev box is as before.
            let k5 = list(vec![entry("k5.dev", "alice.k5.dev")], "k5.dev");
            assert!(needs_platform_cert_in(Mode::On, Some(&k5)));
            assert!(is_legacy_cert_zone(Some(&k5), "k5.dev") && !is_legacy_cert_zone(Some(&k5), "k2.dev"));
        }
    }

    /// The field case (12-09): a k2.dev box whose list holds both our
    /// platform zones and a partner's. k2.dev is the legacy certificate's;
    /// k5.dev is a platform pair (the legacy request with `zone=k5.dev`,
    /// exactly its two names); the partner's zone takes the label-zone
    /// request. Mirrored for a k5.dev box that kept a k2.dev name. A brand
    /// that isn't ours has no platform zones: all three are label zones.
    #[test]
    fn brand_rule_both_platform_zones_and_a_label_zone_split_three_ways() {
        let entries = vec![
            entry("k2.dev", "z3thon.k2.dev"),
            entry("k5.dev", "z3thon.k5.dev"),
            entry("partner.example", "z3thon.partner.example"),
        ];
        let n = list(entries.clone(), "k2.dev");
        let targets = targets_in(Mode::On, Some(&n));
        let zones: Vec<&str> = targets.iter().map(|t| t.zone.as_str()).collect();
        if !crate::brand::IS_OURS {
            assert_eq!(zones, ["k2.dev", "k5.dev", "partner.example"]);
            for t in &targets {
                assert_eq!(cert_path_in(Some(&n), &t.zone), CertPath::Label, "{}", t.zone);
                assert!(!t.is_platform_pair() && t.broker_zone().is_none(), "{}", t.zone);
            }
            return;
        }
        assert_eq!(cert_path_in(Some(&n), "k2.dev"), CertPath::Legacy);
        assert_eq!(cert_path_in(Some(&n), "k5.dev"), CertPath::PlatformPair);
        assert_eq!(cert_path_in(Some(&n), "partner.example"), CertPath::Label);
        assert!(needs_platform_cert_in(Mode::On, Some(&n)), "k2.dev keeps the legacy certificate");
        assert_eq!(zones, ["k5.dev", "partner.example"], "the legacy zone is never a target");
        let k5 = &targets[0];
        assert!(k5.is_platform_pair());
        assert_eq!(k5.broker_zone(), Some("k5.dev"));
        assert_eq!(k5.label(), Some("z3thon"));
        assert_eq!(k5.primary, "z3thon.k5.dev");
        assert_eq!(k5.names, vec!["z3thon.k5.dev", "*.z3thon.k5.dev"]);
        let partner = &targets[1];
        assert!(!partner.is_platform_pair());
        assert_eq!(partner.broker_zone(), None);
        assert_eq!(partner.label(), Some("z3thon"));
        assert_eq!(target_in(Mode::On, Some(&n), "k5.dev").as_ref(), Ok(k5));
        assert_eq!(target_in(Mode::On, Some(&n), "k2.dev"), Err(ZoneCertError::PlatformZone("k2.dev".into())));

        // A k5.dev box that kept its k2.dev name: the mirror.
        let m = list(entries, "k5.dev");
        assert_eq!(cert_path_in(Some(&m), "k5.dev"), CertPath::Legacy);
        assert_eq!(cert_path_in(Some(&m), "k2.dev"), CertPath::PlatformPair);
        let t = targets_in(Mode::On, Some(&m));
        assert_eq!(t.iter().map(|t| t.zone.as_str()).collect::<Vec<_>>(), ["k2.dev", "partner.example"]);
        assert_eq!(t[0].broker_zone(), Some("k2.dev"));
        assert_eq!(t[0].names, vec!["z3thon.k2.dev", "*.z3thon.k2.dev"]);
    }

    /// The CSR: common name the zone's name, SANs its two names, the box
    /// key's public key, and no key material.
    #[test]
    fn the_csr_names_the_zone_and_carries_the_box_key() {
        with_temp_home(|| {
            let t = partner();
            let pem = csr(&t).expect("csr");
            assert!(!holds_private_key(&pem), "a CSR carries no private key");
            let der = rustls_pemfile::csr(&mut pem.as_bytes()).expect("pem").expect("a csr");
            use x509_parser::prelude::FromDer;
            let (_, req) = x509_parser::certification_request::X509CertificationRequest::from_der(der.as_ref())
                .expect("parse csr");
            let info = &req.certification_request_info;
            let cn: Vec<&str> = info.subject.iter_common_name().map(|a| a.as_str().unwrap()).collect();
            assert_eq!(cn, vec!["alice.partner.example"]);
            let mut sans = Vec::new();
            for ext in req.requested_extensions().expect("extensions") {
                if let x509_parser::extensions::ParsedExtension::SubjectAlternativeName(s) = ext {
                    for n in &s.general_names {
                        if let x509_parser::extensions::GeneralName::DNSName(d) = n {
                            sans.push(d.to_string());
                        }
                    }
                }
            }
            assert_eq!(sans, t.names);
            let key = super::super::tls::load_or_generate_keypair().unwrap();
            assert_eq!(info.subject_pki.subject_public_key.data.as_ref(), key.public_key_raw());
        });
    }

    /// The k2.dev CSR is built the same as before the per-zone path:
    /// the same common name and SANs, from the shared helper.
    #[test]
    fn the_platform_csr_params_are_unchanged() {
        let p = super::super::tls::csr_params_for(&format!("myserver.{P}"), &super::super::tls::sans_in("myserver", P))
            .unwrap();
        let cn: Vec<String> = p
            .distinguished_name
            .iter()
            .map(|(_, v)| match v {
                rcgen::DnValue::Utf8String(s) => s.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(cn, vec![format!("myserver.{P}")]);
        assert_eq!(p.subject_alt_names.len(), 2);
    }

    #[test]
    fn a_good_chain_is_checked_and_installed_0644_in_a_0700_folder() {
        with_temp_home(|| {
            let key = super::super::tls::load_or_generate_keypair().unwrap();
            let chain = chain_for(&["alice.partner.example", "*.alice.partner.example"], &key, -1, 89);
            let c = import(&partner(), &chain).expect("a good chain is taken");
            assert_eq!(c.names, partner().names);
            assert_eq!(installed("partner.example").as_deref(), Some(chain.as_str()));
            assert!(installed_checked(&partner(), &key).is_some());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let p = chain_path("partner.example").unwrap();
                fn mode(p: &std::path::Path) -> u32 {
                    fs::metadata(p).unwrap().permissions().mode() & 0o777
                }
                assert_eq!(mode(&p), 0o644);
                assert_eq!(mode(p.parent().unwrap()), 0o700);
                assert_eq!(mode(&super::super::tls::key_path()), 0o600, "the box key stays 0600");
            }
            remove("partner.example");
            assert_eq!(installed("partner.example"), None);
            assert!(super::super::tls::key_path().exists(), "removing a chain keeps the box key");
        });
    }

    /// The import bite: a chain for another key is refused and nothing is
    /// installed.
    #[test]
    fn a_chain_for_another_key_is_refused() {
        with_temp_home(|| {
            let _box_key = super::super::tls::load_or_generate_keypair().unwrap();
            let other = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
            let chain = chain_for(&["alice.partner.example", "*.alice.partner.example"], &other, -1, 89);
            assert_eq!(import(&partner(), &chain), Err(ZoneCertError::KeyMismatch));
            assert_eq!(installed("partner.example"), None);
        });
    }

    /// A private key anywhere in what came back is refused, before
    /// anything else is read, and nothing is installed.
    #[test]
    fn a_chain_with_a_key_in_it_is_refused() {
        with_temp_home(|| {
            let key = super::super::tls::load_or_generate_keypair().unwrap();
            let chain = chain_for(&["alice.partner.example", "*.alice.partner.example"], &key, -1, 89);
            let stray = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
            for with_key in [format!("{chain}{}", stray.serialize_pem()), format!("{}{chain}", key.serialize_pem())] {
                assert_eq!(import(&partner(), &with_key), Err(ZoneCertError::KeyInAnswer));
            }
            assert_eq!(installed("partner.example"), None);
        });
    }

    #[test]
    fn names_dates_and_garbage_are_checked() {
        with_temp_home(|| {
            let key = super::super::tls::load_or_generate_keypair().unwrap();
            let t = partner();
            let now = super::super::cert_broker::now_unix();
            let only_name = chain_for(&["alice.partner.example"], &key, -1, 89);
            assert_eq!(
                check_chain(&t, &only_name, &key, now),
                Err(ZoneCertError::NamesNotCovered(vec!["*.alice.partner.example".into()]))
            );
            let extra = chain_for(&["alice.partner.example", "*.alice.partner.example", "bob.partner.example"], &key, -1, 89);
            assert_eq!(
                check_chain(&t, &extra, &key, now),
                Err(ZoneCertError::ExtraNames(vec!["bob.partner.example".into()]))
            );
            let expired = chain_for(&["alice.partner.example", "*.alice.partner.example"], &key, -90, -1);
            assert_eq!(check_chain(&t, &expired, &key, now), Err(ZoneCertError::NotInDate));
            let future = chain_for(&["alice.partner.example", "*.alice.partner.example"], &key, 2, 90);
            assert_eq!(check_chain(&t, &future, &key, now), Err(ZoneCertError::NotInDate));
            assert!(matches!(check_chain(&t, "", &key, now), Err(ZoneCertError::BadChain(_))));
            assert!(matches!(check_chain(&t, "not a pem", &key, now), Err(ZoneCertError::BadChain(_))));
        });
    }

    /// A chain of more than four certificates is refused, and nothing is
    /// installed.
    #[test]
    fn a_chain_longer_than_four_is_refused() {
        with_temp_home(|| {
            let key = super::super::tls::load_or_generate_keypair().unwrap();
            let chain = chain_for(&["alice.partner.example", "*.alice.partner.example"], &key, -1, 89);
            let ca = chain[chain.rfind("-----BEGIN CERTIFICATE-----").unwrap()..].to_string();
            let four = format!("{chain}{ca}{ca}");
            assert_eq!(four.matches("BEGIN CERTIFICATE").count(), 4);
            assert!(check_chain(&partner(), &four, &key, super::super::cert_broker::now_unix()).is_ok());
            let five = format!("{four}{ca}");
            assert_eq!(import(&partner(), &five), Err(ZoneCertError::ChainTooLong(5)));
            assert_eq!(installed("partner.example"), None);
        });
    }

    /// The name going into the CN and SANs is checked where the target is
    /// made (the routes and the renewer), not only where the list is
    /// stored: one lowercase DNS label, no wildcard, no dot, no upper case.
    #[test]
    fn only_one_lowercase_label_goes_into_the_csr() {
        assert_eq!(check_entry(&entry("partner.example", "alice.partner.example")), Ok(()));
        assert_eq!(check_entry(&entry("partner.example", "a-1.partner.example")), Ok(()));
        for bad in [
            "a.b.partner.example",
            "*.partner.example",
            "ALICE.partner.example",
            "-alice.partner.example",
            "alice-.partner.example",
            "al_ice.partner.example",
            ".partner.example",
            "alice.globex.example",
            format!("{}.partner.example", "a".repeat(64)).as_str(),
        ] {
            let e = entry("partner.example", bad);
            assert_eq!(check_entry(&e), Err(ZoneCertError::BadName(bad.to_string())), "{bad}");
            let n = list(vec![e], "partner.example");
            assert_eq!(target_in(Mode::On, Some(&n), "partner.example"), Err(ZoneCertError::BadName(bad.to_string())));
            assert!(targets_in(Mode::On, Some(&n)).is_empty(), "{bad}");
        }
        let bad_zone = entry("Partner.example", "alice.Partner.example");
        assert!(matches!(check_entry(&bad_zone), Err(ZoneCertError::BadName(_))));
    }

    /// A zone that is not a plain hostname never becomes a path.
    #[test]
    fn chain_path_takes_only_plain_zone_names() {
        with_temp_home(|| {
            assert!(chain_path("partner.example").is_some());
            for bad in ["", "..", "../x.example", "a/b.example", "Partner.example", "127.0.0.1", "example", "x..example"] {
                assert_eq!(chain_path(bad), None, "{bad:?}");
            }
        });
    }
}
