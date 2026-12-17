//! Per-peer dial URL (id vs route) + air-gap / LAN policy.
//!
//! F2: fingerprint is identity; the **base URL** (scheme+host+port) is the
//! dial target. If a hint is already `http(s)://…`, dial it. A full host
//! (anything with a dot, a colon or a slash) is dialed as given, never
//! with a zone added; only a bare label is shorthand, and it means the
//! zone this box's own names are under ([`peer_label_zone`]: this brand's
//! box zone, or k2.dev on a K5 box that kept its k2.dev names). So a box
//! of another brand (or a k2.dev box, from a partner's) is reached only by
//! the full host the owner enters, never found from a label. Never append the zone when
//! air-gap is on.
//! F6: LAN v1 is HTTP; HTTPS to RFC1918 is a teaching error.
//! F7: air-gap may dial RFC1918 / Tailscale / explicit `http://`; refuse
//! the Connect zones (every zone of ours, `hosts::ZONES`). No SYN on a
//! refused URL.
//!
//! No bearer goes to a peer: every request to one is signed by this box's
//! federation key (the envelope, or the roster query's signature) and
//! carries no `Authorization`, cookie or token header. Trust is the
//! pairing keys alone.
use crate::{box_zone, login_name};

/// Teaching copy when air-gap would hit the Connect zone: this brand's box
/// zone and sign-in name.
pub const AIRGAP_CONNECT_REFUSE: &str =
    concat!("Air-gap is on (K2_AIRGAP=1). This daemon will not dial *.", box_zone!(), " or ", login_name!(), ".");

/// Teaching copy for HTTPS to a private LAN address (F6).
pub const LAN_HTTPS_REFUSE: &str =
    "LAN federation uses HTTP (air-gap D2). HTTPS to a private RFC1918 address is not supported in v1.";

/// Trim trailing slashes from a base URL.
pub fn trim_base(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

/// True iff `s` is already an absolute HTTP(S) URL.
pub fn is_absolute_http_url(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 8
        && (t[..7].eq_ignore_ascii_case("http://") || t[..8].eq_ignore_ascii_case("https://"))
}

/// Host[:port] of a base URL or bare host hint (no scheme/path).
pub fn host_port(url_or_host: &str) -> String {
    let s = url_or_host.trim().trim_end_matches('/');
    let lower = s.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        &s[s.len() - r.len()..]
    } else if let Some(r) = lower.strip_prefix("http://") {
        &s[s.len() - r.len()..]
    } else {
        s
    };
    rest.split('/').next().unwrap_or(rest).to_string()
}

/// Hostname without port (IPv6 out of v1).
pub fn hostname_only(url_or_host: &str) -> String {
    let hp = host_port(url_or_host);
    match hp.rfind(':') {
        Some(i) if hp[..i].chars().all(|c| c.is_ascii_digit() || c == '.') => hp[..i].to_string(),
        _ => hp,
    }
}

fn parse_ipv4(host: &str) -> Option<[u8; 4]> {
    let h = hostname_only(host);
    let mut out = [0u8; 4];
    let mut n = 0usize;
    for part in h.split('.') {
        if n == 4 {
            return None;
        }
        if part.is_empty() || part.len() > 3 || !part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let v: u8 = part.parse().ok()?;
        if part.len() > 1 && part.starts_with('0') {
            return None;
        }
        out[n] = v;
        n += 1;
    }
    if n == 4 {
        Some(out)
    } else {
        None
    }
}

/// RFC1918: 10/8, 172.16/12, 192.168/16.
pub fn is_rfc1918_host(host: &str) -> bool {
    match parse_ipv4(host) {
        Some([10, _, _, _]) => true,
        Some([172, b, _, _]) if (16..=31).contains(&b) => true,
        Some([192, 168, _, _]) => true,
        _ => false,
    }
}

/// Tailscale CGNAT 100.64/10.
pub fn is_tailscale_ip_host(host: &str) -> bool {
    match parse_ipv4(host) {
        Some([100, b, _, _]) if (64..128).contains(&b) => true,
        _ => false,
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    match parse_ipv4(host) {
        Some([127, _, _, _]) => true,
        _ => {
            let h = host_port(host).to_ascii_lowercase();
            h == "localhost" || h.starts_with("localhost:")
        }
    }
}

pub fn is_ts_net_host(host: &str) -> bool {
    let h = hostname_only(host).to_ascii_lowercase();
    h == "ts.net" || h.ends_with(".ts.net")
}

/// One of the Connect zones, or a name under one: every zone of ours
/// (`hosts::ZONES`: k2.dev, k5.dev and this brand's own zones). Only
/// air-gap asks, to REFUSE such a host, so a longer list fails closed. A
/// port is not part of the name (`http://zoe.k2.dev:38471` is under it).
pub fn is_connect_zone_host(host: &str) -> bool {
    let hp = host_port(host).to_ascii_lowercase();
    let h = match hp.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => hp.as_str(),
    };
    crate::hosts::in_zone(h)
}

/// Bare Connect routing label: no dot, no colon, not a URL (e.g. `"box1"`).
pub fn is_connect_subdomain_label(hint: &str) -> bool {
    let h = hint.trim();
    if h.is_empty() || is_absolute_http_url(h) {
        return false;
    }
    !h.contains('.') && !h.contains(':') && !h.contains('/')
}

fn scheme_of(url: &str) -> Option<&'static str> {
    let t = url.trim();
    if t.len() >= 8 && t[..8].eq_ignore_ascii_case("https://") {
        Some("https")
    } else if t.len() >= 7 && t[..7].eq_ignore_ascii_case("http://") {
        Some("http")
    } else {
        None
    }
}

/// Normalize a pair `--url` / `baseUrl`. Rejects empty, missing host, or
/// non-http(s) schemes.
pub fn normalize_base_url(raw: &str) -> Result<String, String> {
    let s = trim_base(raw);
    if s.is_empty() {
        return Err("empty federation base URL".into());
    }
    if !is_absolute_http_url(&s) {
        return Err(format!(
            "federation URL must be http(s)://host[:port] (got {raw:?})"
        ));
    }
    let host = host_port(&s);
    if host.is_empty() {
        return Err("federation URL is missing a host".into());
    }
    Ok(s)
}

/// F6: HTTPS to RFC1918 is a teaching error (LAN v1 is HTTP).
pub fn assert_lan_http(url: &str) -> Result<(), String> {
    if scheme_of(url) == Some("https") && is_rfc1918_host(url) {
        return Err(LAN_HTTPS_REFUSE.into());
    }
    Ok(())
}

/// Whether air-gap is allowed to dial `url` (already a base URL).
///
/// Allow: RFC1918, Tailscale (CGNAT / `*.ts.net`), explicit `http://` that
/// is not the Connect zone, loopback HTTP (tests / local Caddy).
/// Refuse: `*.k2.dev` / Connect. HTTPS+RFC1918 is refused even off air-gap.
pub fn assert_may_dial(url: &str) -> Result<(), String> {
    let url = trim_base(url);
    if url.is_empty() {
        return Err(if crate::airgap::enabled() {
            AIRGAP_CONNECT_REFUSE.to_string()
        } else {
            "federation peer has no dial URL".into()
        });
    }
    assert_lan_http(&url)?;
    if !crate::airgap::enabled() {
        return Ok(());
    }
    if is_connect_zone_host(&url) {
        return Err(AIRGAP_CONNECT_REFUSE.into());
    }
    let http = scheme_of(&url) == Some("http");
    let host_ok = is_rfc1918_host(&url)
        || is_tailscale_ip_host(&url)
        || is_ts_net_host(&url)
        || is_loopback_host(&url);
    if http || host_ok {
        return Ok(());
    }
    Err(AIRGAP_CONNECT_REFUSE.into())
}

// ── The zone a bare peer label means ──────────────────────────────────

/// The zone every peer saved by a K2 build is under: what a bare label
/// meant before K5.
const K2_ZONE: &str = crate::hosts::FIRST_ZONE;

/// The zone a peer saved (or named) by a bare label is under on this box:
/// `<label>.<this>` is the peer's host. Brand k2: `hosts::ZONE` (k2.dev)
/// always, as before. Another of our brands: the zone this box's own
/// names are under (`tunnel::names::box_platform_zone`), so a K5 box that
/// took over a K2 install and kept its k2.dev names reads the bare labels
/// K2 saved as k2.dev boxes (`rosita` is `rosita.k2.dev`, never
/// `rosita.k5.dev`). With no list held: the zone of the box's own full
/// name when it is paired under one (`alice.k2.dev`:
/// [`own_name_zone_of`]); else, a box paired under a bare label, which
/// can't know its zone before its list ([`known_peer_label_zone`] is
/// `None`), and an unnamed box: the build's zone. A brand that isn't
/// ours: its box zone, as before. A peer saved by a full name or a base
/// URL never reads this. The list held now, with the stored list loaded
/// first when none has been in this process yet (a daemon start, before
/// the first relay refresh).
///
/// Only for dialing and matching. Anything that writes a bare label's
/// zone down (`label_zone::settle`, a pairing that strips the zone, a
/// saved connection's host) asks [`known_peer_label_zone`] and never
/// writes the build's zone as a guess.
pub fn peer_label_zone() -> String {
    known_peer_label_zone().unwrap_or_else(|| peer_label_zone_in(None))
}

/// [`peer_label_zone`] when it is known: `None` while this box is paired
/// under a bare label and holds no names list yet (a K2 box's first boot
/// as K5: its names may be under k2.dev or k5.dev), or its `tunnel.json`
/// can't be read. Always known in brand k2 and in a brand that isn't ours
/// (one zone, whatever the list says).
pub fn known_peer_label_zone() -> Option<String> {
    let names = held_names();
    let own = own_config().ok()?;
    peer_label_zone_for(names.as_ref(), Some(&own))
}

/// [`known_peer_label_zone`] with `cfg` as this box's `tunnel.json` (the
/// caller read it already: `label_zone::settle_now`).
pub fn known_peer_label_zone_with(cfg: &crate::tunnel::config::TunnelConfig) -> Option<String> {
    peer_label_zone_for(held_names().as_ref(), Some(cfg))
}

/// The rule of [`known_peer_label_zone`] over a held list (`names`) and
/// this box's tunnel config (`own`; `None`: no config). A list rules;
/// with none, the zone of the box's own full name ([`own_name_zone_of`]),
/// else `None` for a paired bare label (`label_zone::needs_names_list`),
/// else the build's zone.
pub fn peer_label_zone_for(
    names: Option<&crate::tunnel::names::Names>,
    own: Option<&crate::tunnel::config::TunnelConfig>,
) -> Option<String> {
    if crate::hosts::PRIMARY_ZONE == K2_ZONE || crate::hosts::PLATFORM_ZONE.is_none() || names.is_some() {
        return Some(peer_label_zone_in(names));
    }
    if let Some(zone) = own.and_then(own_name_zone_of) {
        return Some(zone.to_string());
    }
    if own.is_some_and(super::label_zone::needs_names_list) {
        return None;
    }
    Some(peer_label_zone_in(None))
}

/// The zone of this box's own Connect name when `cfg` stores it in full
/// and is paired (`label_zone::is_paired_name`) and it is under one of
/// our platform zones (`hosts::is_platform_zone`): `k2.dev` for
/// `alice.k2.dev`. `None` for a bare label, an unpaired box, or a name
/// under any other zone.
pub fn own_name_zone_of(cfg: &crate::tunnel::config::TunnelConfig) -> Option<&'static str> {
    if !super::label_zone::is_paired_name(cfg) {
        return None;
    }
    let name = cfg.subdomain.trim();
    if !name.contains('.') || crate::hosts::box_label_any_zone(name).is_none() {
        return None;
    }
    let zone = crate::hosts::box_zone_suffix_of(name)?.trim_start_matches('.');
    crate::hosts::is_platform_zone(zone).then_some(zone)
}

/// [`peer_label_zone`] for a given held list.
pub fn peer_label_zone_in(names: Option<&crate::tunnel::names::Names>) -> String {
    if crate::hosts::PRIMARY_ZONE == K2_ZONE {
        return crate::hosts::ZONE.to_string();
    }
    crate::tunnel::names::box_platform_zone_in(names).unwrap_or(crate::hosts::ZONE).to_string()
}

/// [`peer_label_zone`] as a suffix, with its dot (`.k2.dev`).
pub fn peer_label_suffix() -> String {
    format!(".{}", peer_label_zone())
}

/// A peer's host or label lowercased, with a doubled [`peer_label_zone`]
/// (`suffix`, dot included) collapsed and then taken off once: `box1` for
/// `box1.<zone>`. A name under any other zone keeps it.
pub fn bare_peer_label_in(host: &str, suffix: &str) -> String {
    let mut h = host.trim().to_ascii_lowercase();
    let doubled = format!("{suffix}{suffix}");
    while h.ends_with(&doubled) {
        h.truncate(h.len() - suffix.len());
    }
    match h.strip_suffix(suffix) {
        Some(label) => label.to_string(),
        None => h,
    }
}

/// The label a peer may be found by in either of our box zones: the host
/// of its saved base URL when that host is a name under one of our box
/// zones (`hosts::box_zone_suffix_of`), else, with no base URL, its saved
/// subdomain (`hosts::box_label_any_zone`). Never its display label (peer
/// text, never trusted for routing), and never for a peer saved at a LAN
/// address, an IP, a port or a custom domain: such a peer is found only by
/// the name it is saved under.
pub fn peer_alias_label(peer: &super::FederationPeer) -> Option<String> {
    let base = peer.base_url.trim();
    if base.is_empty() {
        return crate::hosts::box_label_any_zone(&peer.subdomain);
    }
    let hp = host_port(base);
    crate::hosts::box_zone_suffix_of(&hp)?;
    crate::hosts::box_label_any_zone(&hp)
}

/// Whether a typed host names `peer` by its label in another of our box
/// zones: `agent::rosita.k2.dev` finds the peer a K5 box lists as
/// `rosita.k5.dev` (or saved as `rosita`), and the other way round. A
/// server's label is one identity in k2.dev and k5.dev; the peer it finds
/// is still pinned by its fingerprint. Only by [`peer_alias_label`]; never
/// an alias outside our zones, and in a brand that isn't ours only its own
/// zone. A lookup goes through [`find_peer_for_host`], which puts the
/// exact match first and refuses two servers by one label.
pub fn peer_label_alias_matches(peer: &super::FederationPeer, host: &str) -> bool {
    match (crate::hosts::box_label_any_zone(host), peer_alias_label(peer)) {
        (Some(want), Some(have)) => want == have,
        _ => false,
    }
}

/// What a typed host names among the paired servers ([`pick_peer_for_host`]).
#[derive(Debug, Clone, PartialEq)]
pub enum PeerPick<'a> {
    /// No peer, or the one it names isn't allowed (`keep`).
    None,
    /// The one server it names.
    One(&'a super::FederationPeer),
    /// Two or more servers (fingerprints) answer to it, in store order:
    /// refused, never the first listed.
    Ambiguous(Vec<&'a super::FederationPeer>),
}

/// The peer of `peers` that `host` names, if `keep` allows it.
///
/// 1. The peers saved under that name (`exact`, which never looks at a
///    display label), whatever `keep` says. One server: it, if `keep`
///    allows it, else none. Two or more servers: [`PeerPick::Ambiguous`].
///    The label in our other zone is then never tried, so a Blocked or
///    Pending `x.k2.dev` never falls through to a Trusted `x.k5.dev`.
/// 2. Else the peers it names by its label in either of our zones
///    ([`peer_label_alias_matches`]), the same way: one server if `keep`
///    allows it, two or more refused.
///
/// A bare label (`x`) is first checked across both: two or more servers
/// among the peers saved under it and those found by it in either of our
/// zones are [`PeerPick::Ambiguous`], whatever zone the exact pass reads
/// it in.
pub fn pick_peer_for_host<'a>(
    peers: &'a [super::FederationPeer],
    host: &str,
    keep: impl Fn(&super::FederationPeer) -> bool,
    exact: impl Fn(&super::FederationPeer) -> bool,
) -> PeerPick<'a> {
    let one_of = |hits: Vec<&'a super::FederationPeer>| -> Option<PeerPick<'a>> {
        let first = *hits.first()?;
        if hits.iter().any(|p| p.fingerprint != first.fingerprint) {
            return Some(PeerPick::Ambiguous(hits));
        }
        Some(if keep(first) { PeerPick::One(first) } else { PeerPick::None })
    };
    let exact_hits: Vec<&'a super::FederationPeer> = peers.iter().filter(|p| exact(p)).collect();
    if is_bare_label(host) {
        // A bare label names that label in either of our zones, whichever
        // zone a reader takes it in (the CLI the build's, this daemon the
        // box's): two servers saved as x.k2.dev and x.k5.dev are refused
        // for `x` everywhere, never one in one reader and the other in the
        // next. One server under both names stays one.
        let mut all = exact_hits.clone();
        for p in peers.iter().filter(|p| peer_label_alias_matches(p, host)) {
            if !all.iter().any(|q| std::ptr::eq(*q, p)) {
                all.push(p);
            }
        }
        if all.iter().any(|p| p.fingerprint != all[0].fingerprint) {
            return PeerPick::Ambiguous(all);
        }
    }
    if let Some(pick) = one_of(exact_hits) {
        return pick;
    }
    one_of(peers.iter().filter(|p| peer_label_alias_matches(p, host)).collect()).unwrap_or(PeerPick::None)
}

/// Whether `host` is a bare Connect label (no zone, no dot, no port):
/// `hosts::box_label_any_zone` gives it back unchanged.
fn is_bare_label(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    crate::hosts::box_label_any_zone(&h).as_deref() == Some(h.as_str())
}

/// [`pick_peer_for_host`]'s one server, if any: none when it names no
/// allowed peer or two or more servers.
pub fn find_peer_for_host<'a>(
    peers: &'a [super::FederationPeer],
    host: &str,
    keep: impl Fn(&super::FederationPeer) -> bool,
    exact: impl Fn(&super::FederationPeer) -> bool,
) -> Option<&'a super::FederationPeer> {
    match pick_peer_for_host(peers, host, keep, exact) {
        PeerPick::One(p) => Some(p),
        PeerPick::None | PeerPick::Ambiguous(_) => None,
    }
}

/// The names list [`peer_label_zone`] reads: the one held now.
#[cfg(not(any(test, feature = "test-util")))]
fn held_names() -> Option<crate::tunnel::names::Names> {
    box_names()
}

/// This box's `tunnel.json` as [`known_peer_label_zone`] reads it.
#[cfg(not(any(test, feature = "test-util")))]
fn own_config() -> Result<crate::tunnel::config::TunnelConfig, String> {
    read_own_config()
}

/// This box's `tunnel.json` (without the token), read again only when
/// the file changed (its path, size or modified time): bare labels are
/// dialed and matched often, and the file seldom changes.
fn read_own_config() -> Result<crate::tunnel::config::TunnelConfig, String> {
    type Seen = (std::path::PathBuf, u64, Option<std::time::SystemTime>);
    static CACHE: std::sync::Mutex<Option<(Seen, crate::tunnel::config::TunnelConfig)>> = std::sync::Mutex::new(None);
    let path = crate::tunnel::config::config_path();
    let seen: Seen = match std::fs::metadata(&path) {
        Ok(m) => (path, m.len(), m.modified().ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(crate::tunnel::config::TunnelConfig::default()),
        Err(e) => return Err(format!("stat {}: {e}", path.display())),
    };
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((was, cfg)) = cache.as_ref() {
        if *was == seen && seen.2.is_some() {
            return Ok(cfg.clone());
        }
    }
    let cfg = crate::tunnel::config::load_without_token()?;
    *cache = Some((seen, cfg.clone()));
    Ok(cfg)
}

/// This box's names list, the stored one loaded first when none has been
/// in this process yet: a bare label dialed at a daemon start (before the
/// first relay refresh) reads the box's own zone, never the build's by
/// default. Test builds read their own list instead ([`held_names`]).
#[cfg_attr(all(not(test), feature = "test-util"), allow(dead_code))]
fn box_names() -> Option<crate::tunnel::names::Names> {
    crate::tunnel::names::ensure_loaded();
    crate::tunnel::names::current()
}

// Test builds never read the box's real list. They read a per-thread list,
// else one shared under the process-wide env lock (none by default: the
// build's zone), so a test holding a names list never moves another
// test's peers.
#[cfg(any(test, feature = "test-util"))]
thread_local! {
    static HELD_NAMES_FOR_TEST: std::cell::RefCell<Option<crate::tunnel::names::Names>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, feature = "test-util"))]
static SHARED_NAMES_FOR_TEST: std::sync::Mutex<Option<crate::tunnel::names::Names>> = std::sync::Mutex::new(None);

#[cfg(any(test, feature = "test-util"))]
fn held_names() -> Option<crate::tunnel::names::Names> {
    HELD_NAMES_FOR_TEST
        .with(|n| n.borrow().clone())
        .or_else(|| SHARED_NAMES_FOR_TEST.lock().unwrap_or_else(|p| p.into_inner()).clone())
}

// Test builds never read the machine's real `tunnel.json` for the zone of
// bare labels: an unnamed box (the build's zone) unless a test on this
// thread reads its temp home's ([`read_own_config_for_test`]).
#[cfg(any(test, feature = "test-util"))]
thread_local! {
    static READ_OWN_CONFIG_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(any(test, feature = "test-util"))]
fn own_config() -> Result<crate::tunnel::config::TunnelConfig, String> {
    if READ_OWN_CONFIG_FOR_TEST.with(|r| r.get()) {
        read_own_config()
    } else {
        Ok(crate::tunnel::config::TunnelConfig::default())
    }
}

/// While it lives, [`peer_label_zone`] on this thread reads the
/// `tunnel.json` of the home in use, as a daemon does (tests, under a
/// temp home).
#[cfg(any(test, feature = "test-util"))]
#[must_use = "the config is read only while the guard lives"]
pub struct OwnConfigForTest(());

#[cfg(any(test, feature = "test-util"))]
impl Drop for OwnConfigForTest {
    fn drop(&mut self) {
        READ_OWN_CONFIG_FOR_TEST.with(|r| r.set(false));
    }
}

/// [`OwnConfigForTest`] (tests).
#[cfg(any(test, feature = "test-util"))]
pub fn read_own_config_for_test() -> OwnConfigForTest {
    READ_OWN_CONFIG_FOR_TEST.with(|r| r.set(true));
    OwnConfigForTest(())
}

/// The k2.dev list ([`hold_k2_dev_names_for_test`]) held for every thread,
/// for a test whose handlers run on other threads (`spawn_blocking`, a
/// stub server), until it drops. It keeps the process-wide env lock
/// meanwhile, so it is for tests that run under that lock
/// (`with_temp_home`) (tests).
#[cfg(any(test, feature = "test-util"))]
#[must_use = "the list is let go when the guard drops"]
pub struct SharedNamesForTest {
    _lock: crate::test_env::EnvLock,
}

#[cfg(any(test, feature = "test-util"))]
impl Drop for SharedNamesForTest {
    fn drop(&mut self) {
        *SHARED_NAMES_FOR_TEST.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

/// Share the list every box that came from K2 holds with every thread
/// until the guard drops (tests; see [`SharedNamesForTest`]).
#[cfg(any(test, feature = "test-util"))]
pub fn share_k2_dev_names_for_test() -> SharedNamesForTest {
    let lock = crate::test_env::lock();
    *SHARED_NAMES_FOR_TEST.lock().unwrap_or_else(|p| p.into_inner()) =
        Some(names_for_test("zephyr", K2_ZONE, &crate::hosts::ZONES[..2]));
    SharedNamesForTest { _lock: lock }
}

/// Hold `names` as this box's list for [`peer_label_zone`] on this thread
/// (tests). `None` lets go.
#[cfg(any(test, feature = "test-util"))]
pub fn hold_names_for_test(names: Option<crate::tunnel::names::Names>) {
    HELD_NAMES_FOR_TEST.with(|n| *n.borrow_mut() = names);
}

/// A names list held on this thread for [`peer_label_zone`] until it drops
/// (tests; even on panic).
#[cfg(any(test, feature = "test-util"))]
#[must_use = "the list is let go when the guard drops"]
pub struct HeldNamesForTest(());

#[cfg(any(test, feature = "test-util"))]
impl Drop for HeldNamesForTest {
    fn drop(&mut self) {
        hold_names_for_test(None);
    }
}

/// Hold [`names_for_test`]`("zephyr", primary, zones)` on this thread
/// until the guard drops (tests).
#[cfg(any(test, feature = "test-util"))]
pub fn hold_list_for_test(primary: &str, zones: &[&str]) -> HeldNamesForTest {
    hold_names_for_test(Some(names_for_test("zephyr", primary, zones)));
    HeldNamesForTest(())
}

/// Hold the list every box that came from K2 holds (primary k2.dev, names
/// in k2.dev and k5.dev) on this thread until the guard drops (tests): the
/// real state of a K5 box after the takeover. In brand k2 it changes
/// nothing.
#[cfg(any(test, feature = "test-util"))]
pub fn hold_k2_dev_names_for_test() -> HeldNamesForTest {
    hold_list_for_test(K2_ZONE, &crate::hosts::ZONES[..2])
}

/// A names list with one `label.<zone>` entry per zone, `primary` first
/// among them (tests).
#[cfg(any(test, feature = "test-util"))]
pub fn names_for_test(label: &str, primary: &str, zones: &[&str]) -> crate::tunnel::names::Names {
    crate::tunnel::names::Names {
        version: 1,
        primary_zone: primary.to_string(),
        entries: zones
            .iter()
            .map(|z| crate::tunnel::names::NameEntry {
                zone: z.to_string(),
                fqdn: format!("{label}.{z}"),
                features: vec!["e2e".to_string()],
                turn: None,
            })
            .collect(),
    }
}

/// Resolve the dial base URL from a peer row (no env override).
///
/// Prefer `base_url`. If the subdomain hint is already `http(s)://…`, use
/// it. A full host is dialed over https as given; a bare label means the
/// zone bare peer labels are under ([`peer_label_zone`]:
/// `https://<label>.<zone>`), except a reserved label in
/// a brand that isn't ours, which is never dialed (`""`). Air-gap never adds the
/// zone; Connect labels stay unroutable until an explicit LAN/Tailscale URL
/// is stored.
pub fn resolve_peer_base_url(subdomain: &str, base_url: &str) -> String {
    let stored = base_url.trim();
    if !stored.is_empty() {
        return trim_base(stored);
    }
    let hint = subdomain.trim();
    if is_absolute_http_url(hint) {
        return trim_base(hint);
    }
    if crate::airgap::enabled() {
        if hint.is_empty() || is_connect_subdomain_label(hint) || is_connect_zone_host(hint) {
            return String::new();
        }
        // Already a host:port / RFC1918 / Tailscale MagicDNS — HTTP LAN v1.
        return format!("http://{}", hint.trim_end_matches('/'));
    }
    let n = crate::connections::normalize_remote_host(hint);
    if n.is_empty() {
        n
    } else if is_connect_subdomain_label(&n) && crate::brand::REFUSES_RESERVED_LABELS && crate::brand::label_is_reserved(&n) {
        // A reserved label is never a server of a brand that isn't ours, nor
        // of brand k5 (k5.dev; REFUSES_RESERVED_LABELS)
        // (`www`, `mail`: the brand's own site and mail under its domain).
        String::new()
    } else if is_connect_subdomain_label(&n) {
        format!("https://{n}.{}", peer_label_zone())
    } else {
        format!("https://{n}")
    }
}

/// Host string for `agent::<host>` (F5): saved host:port, not `name::lan`.
pub fn peer_address_host(subdomain: &str, base_url: &str) -> String {
    let base = resolve_peer_base_url(subdomain, base_url);
    if !base.is_empty() {
        return crate::connections::normalize_remote_host(&host_port(&base));
    }
    crate::connections::normalize_remote_host(subdomain)
}

/// Operator override for this daemon's advertised pair-back URL.
/// Distinct from `K2_FEDERATION_INBOUND_BASE` (test dial-target override).
pub const ADVERTISE_URL_ENV: &str = "K2_FEDERATION_ADVERTISE_URL";

/// Optional advertised TCP port when [`ADVERTISE_URL_ENV`] is unset.
pub const ADVERTISE_PORT_ENV: &str = "K2_FEDERATION_ADVERTISE_PORT";

/// Air-gap Caddy LAN front (daemon stays loopback).
/// 38471 plus the brand's `machine.port_offset` (0 in brand/k2).
pub const AIRGAP_ADVERTISE_PORT: u16 = 38471 + crate::brand::machine::PORT_OFFSET;

/// This daemon's LAN/Tailscale URL for pair-back. Never loopback / localhost.
/// Empty when nothing routable is known.
pub fn advertised_federation_base() -> String {
    advertised_federation_base_from(
        std::env::var(ADVERTISE_URL_ENV).ok().as_deref(),
        parse_advertise_port_env(std::env::var(ADVERTISE_PORT_ENV).ok().as_deref()),
        crate::airgap::enabled(),
        crate::listen::lan_bound(),
        daemon_http_port(),
        &local_ipv4_addrs(),
    )
}

fn parse_advertise_port_env(raw: Option<&str>) -> Option<u16> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    match s.parse::<u16>() {
        Ok(p) if p != 0 => Some(p),
        _ => None,
    }
}

fn daemon_http_port() -> Option<u16> {
    crate::port_claim::read_port_file(&crate::paths::k2_home().join("daemon.port"))
}

/// Pick among already-collected IPv4s (unit-tested with a fake iface list).
/// Prefers RFC1918, then Tailscale CGNAT, then any other non-loopback.
pub fn pick_advertise_ipv4(addrs: &[std::net::Ipv4Addr]) -> Option<std::net::Ipv4Addr> {
    fn usable(ip: std::net::Ipv4Addr) -> bool {
        !ip.is_loopback()
            && !ip.is_unspecified()
            && !ip.is_broadcast()
            && !ip.is_multicast()
            && !ip.is_link_local()
    }
    fn rank(ip: std::net::Ipv4Addr) -> u8 {
        let s = ip.to_string();
        if is_rfc1918_host(&s) {
            0
        } else if is_tailscale_ip_host(&s) {
            1
        } else {
            2
        }
    }
    addrs
        .iter()
        .copied()
        .filter(|ip| usable(*ip))
        .min_by_key(|ip| rank(*ip))
}

fn sanitize_advertise_url(raw: &str) -> Option<String> {
    let url = normalize_base_url(raw).ok()?;
    if is_loopback_host(&url) {
        return None;
    }
    if assert_lan_http(&url).is_err() {
        return None;
    }
    Some(url)
}

pub(crate) fn advertised_federation_base_from(
    env_url: Option<&str>,
    env_port: Option<u16>,
    airgap: bool,
    lan_bound: bool,
    daemon_port: Option<u16>,
    ifaces: &[std::net::Ipv4Addr],
) -> String {
    if let Some(raw) = env_url {
        if let Some(url) = sanitize_advertise_url(raw) {
            return url;
        }
    }
    let port = if let Some(p) = env_port.filter(|p| *p != 0) {
        p
    } else if airgap {
        AIRGAP_ADVERTISE_PORT
    } else if lan_bound {
        match daemon_port.filter(|p| *p != 0) {
            Some(p) => p,
            None => return String::new(),
        }
    } else {
        return String::new();
    };
    match pick_advertise_ipv4(ifaces) {
        Some(ip) => format!("http://{ip}:{port}"),
        None => String::new(),
    }
}

fn local_ipv4_addrs() -> Vec<std::net::Ipv4Addr> {
    #[cfg(unix)]
    {
        unix_ipv4_addrs()
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}

#[cfg(unix)]
fn unix_ipv4_addrs() -> Vec<std::net::Ipv4Addr> {
    use std::net::Ipv4Addr;
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return out;
        }
        let mut p = ifap;
        while !p.is_null() {
            let ifa = &*p;
            let up = (ifa.ifa_flags as u32) & (libc::IFF_UP as u32) != 0;
            if up && !ifa.ifa_addr.is_null() {
                let family = (*ifa.ifa_addr).sa_family as u32;
                if family == libc::AF_INET as u32 {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    out.push(Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes()));
                }
            }
            p = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::HOME_LOCK;

    /// `K2_AIRGAP` under the ONE env lock (restored on drop, even on
    /// panic); also resets the in-memory air-gap setting.
    struct AirgapEnv {
        _var: crate::test_env::EnvVar,
    }
    impl AirgapEnv {
        fn set(val: Option<&str>) -> Self {
            let var = match val {
                Some(v) => crate::test_env::EnvVar::set(crate::airgap::ENV_VAR, v),
                None => crate::test_env::EnvVar::remove(crate::airgap::ENV_VAR),
            };
            crate::airgap::set_setting_enabled(false);
            Self { _var: var }
        }
    }
    impl Drop for AirgapEnv {
        fn drop(&mut self) {
            crate::airgap::set_setting_enabled(false);
        }
    }

    #[test]
    fn host_port_strips_scheme_and_path() {
        assert_eq!(
            host_port("http://192.168.1.50:38471/cli/x"),
            "192.168.1.50:38471"
        );
        assert_eq!(host_port("https://box1.k2.dev"), "box1.k2.dev");
        assert_eq!(host_port("box.ts.net"), "box.ts.net");
    }

    #[test]
    fn rfc1918_and_tailscale_and_zone() {
        assert!(is_rfc1918_host("192.168.1.50:38471"));
        assert!(is_rfc1918_host("10.0.0.4"));
        assert!(is_rfc1918_host("172.16.9.1"));
        assert!(!is_rfc1918_host("172.15.0.1"));
        assert!(is_tailscale_ip_host("100.64.0.1"));
        assert!(is_ts_net_host("box.ts.net"));
        assert!(is_connect_zone_host("foo.k2.dev"));
        assert!(is_connect_zone_host("https://foo.k2.dev"));
        assert!(is_connect_zone_host("https://Foo.K2.dev:443/x"));
        assert!(!is_connect_zone_host("192.168.1.50:38471"));
        assert!(!is_connect_zone_host("foo.k2.dev.example.com"));
        assert!(is_connect_subdomain_label("box1"));
        assert!(!is_connect_subdomain_label("192.168.1.50:38471"));
        assert!(!is_connect_subdomain_label("http://x"));
        assert!(is_loopback_host("127.0.0.1:38471"));
        assert!(is_loopback_host("http://localhost:38471"));
        assert!(is_loopback_host("localhost"));
        assert!(!is_loopback_host("192.168.1.40:38471"));
    }

    #[test]
    fn https_rfc1918_is_teaching_error() {
        let err = assert_lan_http("https://192.168.1.50:38471").expect_err("https lan");
        assert!(err.contains("HTTP"), "got {err}");
        assert_lan_http("http://192.168.1.50:38471").expect("http lan ok");
        assert_lan_http("https://box1.k2.dev").expect("connect https ok");
    }

    #[cfg(not(feature = "airgap"))]
    #[test]
    fn resolve_connect_appends_zone_when_not_airgap() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("0"));
        assert_eq!(resolve_peer_base_url("box1", ""), format!("https://{}", crate::hosts::box_host("box1")));
        assert_eq!(
            resolve_peer_base_url(&crate::hosts::box_host("box1"), ""),
            format!("https://{}", crate::hosts::box_host("box1"))
        );
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(resolve_peer_base_url("box1", ""), "https://box1.k2.dev");
        }
    }

    /// Label shorthand means this brand's own box zone, and nothing else: a
    /// full host (a dot, a colon or a slash) is dialed as the owner gave
    /// it, never with the zone added, in any brand. So a box of another
    /// brand is reached only by its full host.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn brand_rule_a_full_host_is_dialed_as_given_and_a_label_means_the_brand_zone() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("0"));
        let zone = crate::hosts::ZONE;
        assert!(!crate::brand::label_is_reserved("zoe"), "the sample label is a name a server can take");
        assert_eq!(resolve_peer_base_url("zoe", ""), format!("https://zoe.{zone}"));
        assert_eq!(resolve_peer_base_url(" Zoe ", ""), format!("https://zoe.{zone}"));
        for full in [
            "zoe.k2.dev",
            "zoe.k5.dev",
            "zoe.box.desk.example.invalid",
            "peer.example.com",
            "box.ts.net",
            "peer.example.com:8443",
        ] {
            assert_eq!(resolve_peer_base_url(full, ""), format!("https://{full}"), "{full}");
        }
        assert_eq!(
            resolve_peer_base_url(&format!("zoe.{zone}.{zone}"), ""),
            format!("https://zoe.{zone}"),
            "a doubled zone is collapsed, as before"
        );
        assert_eq!(resolve_peer_base_url("", ""), "");
    }

    /// A reserved label is never dialed as a server of a brand that isn't
    /// ours (its site, its mail, a label it lists as its own): the label
    /// shorthand gives `""`. Ours dial it under the zone, as before; a full
    /// host is dialed as given in every brand.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn brand_rule_a_reserved_label_is_never_dialed() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("0"));
        let zone = crate::hosts::ZONE;
        let mut labels = vec!["www", "mail", "edge", "b1", "42"];
        labels.extend(crate::hosts::RESERVED_EXTRAS.iter().copied());
        for l in labels {
            let want = if crate::brand::REFUSES_RESERVED_LABELS { String::new() } else { format!("https://{l}.{zone}") };
            assert_eq!(resolve_peer_base_url(l, ""), want, "{l}");
            assert_eq!(resolve_peer_base_url(&format!("{l}.{zone}"), ""), format!("https://{l}.{zone}"), "a full host");
        }
        assert_eq!(resolve_peer_base_url("box1", ""), format!("https://box1.{zone}"));
    }

    /// The air-gap refusal names this brand's own box zone and sign-in name:
    /// a brand that isn't ours never names k2.dev in it.
    #[test]
    fn brand_rule_the_air_gap_refusal_names_the_brand_zone() {
        let zone = crate::hosts::ZONE;
        assert!(AIRGAP_CONNECT_REFUSE.contains(&format!("will not dial *.{zone} or {}.", crate::brand::LOGIN_NAME)), "{AIRGAP_CONNECT_REFUSE}");
        if !crate::brand::IS_OURS {
            assert!(!AIRGAP_CONNECT_REFUSE.contains("k2.dev"), "{AIRGAP_CONNECT_REFUSE}");
        }
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(AIRGAP_CONNECT_REFUSE, "Air-gap is on (K2_AIRGAP=1). This daemon will not dial *.k2.dev or K2 Connect.");
        }
    }

    #[test]
    fn resolve_absolute_hint_is_used_as_is() {
        assert_eq!(
            resolve_peer_base_url("", "http://192.168.1.50:38471/"),
            "http://192.168.1.50:38471"
        );
        assert_eq!(
            resolve_peer_base_url("http://10.0.0.5:38471", ""),
            "http://10.0.0.5:38471"
        );
    }

    #[test]
    fn airgap_never_concatenates_k2_dev() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("1"));
        let url = resolve_peer_base_url("box1", "");
        assert!(
            !url.contains("k2.dev"),
            "air-gap must not append .k2.dev; got {url:?}"
        );
        assert!(
            url.is_empty(),
            "Connect label is unroutable under air-gap without a LAN URL; got {url:?}"
        );
        let lan = resolve_peer_base_url("192.168.1.50:38471", "");
        assert_eq!(lan, "http://192.168.1.50:38471");
        assert!(!lan.contains("k2.dev"));
        let stored = resolve_peer_base_url("box1", "http://192.168.1.50:38471");
        assert_eq!(stored, "http://192.168.1.50:38471");
        assert!(!stored.contains("k2.dev"));
    }

    #[test]
    fn airgap_may_dial_lan_http_refuses_k2_dev() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("1"));
        assert_may_dial("http://192.168.1.50:38471").expect("lan http");
        assert_may_dial("http://100.64.1.2:38471").expect("tailscale http");
        assert_may_dial("http://box.ts.net:38471").expect("ts.net");
        assert_may_dial("http://127.0.0.1:9").expect("loopback http tests");
        let err = assert_may_dial("https://foo.k2.dev").expect_err("connect");
        assert!(
            err.contains("k2.dev") || err.contains("Air-gap"),
            "got {err}"
        );
        assert_may_dial("").expect_err("empty");
    }

    /// Air-gap refuses every zone of ours, this brand's own included, and
    /// a label is never routed under it.
    #[test]
    fn airgap_refuses_every_connect_zone() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("1"));
        for zone in crate::hosts::ZONES {
            for url in [format!("https://zoe.{zone}"), format!("http://zoe.{zone}:38471")] {
                assert_eq!(assert_may_dial(&url), Err(AIRGAP_CONNECT_REFUSE.to_string()), "{url}");
            }
            assert_eq!(resolve_peer_base_url(&format!("zoe.{zone}"), ""), "", "{zone}");
        }
        assert_eq!(resolve_peer_base_url("zoe", ""), "");
    }

    #[test]
    fn peer_address_host_keeps_lan_host_port() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("1"));
        assert_eq!(
            peer_address_host("", "http://192.168.1.50:38471"),
            "192.168.1.50:38471"
        );
        assert_ne!(peer_address_host("", "http://192.168.1.50:38471"), "lan");
    }

    #[test]
    fn pick_advertise_ipv4_skips_loopback_prefers_rfc1918() {
        use std::net::Ipv4Addr;
        let loopback = Ipv4Addr::new(127, 0, 0, 1);
        let link_local = Ipv4Addr::new(169, 254, 1, 1);
        let lan = Ipv4Addr::new(192, 168, 1, 40);
        let ts = Ipv4Addr::new(100, 64, 1, 2);
        let public = Ipv4Addr::new(8, 8, 8, 8);
        assert_eq!(pick_advertise_ipv4(&[loopback]), None);
        assert_eq!(pick_advertise_ipv4(&[loopback, link_local]), None);
        assert_eq!(pick_advertise_ipv4(&[loopback, lan]), Some(lan));
        assert_eq!(pick_advertise_ipv4(&[public, lan]), Some(lan));
        assert_eq!(pick_advertise_ipv4(&[public, ts]), Some(ts));
        assert_eq!(pick_advertise_ipv4(&[ts, lan]), Some(lan));
        assert_eq!(
            pick_advertise_ipv4(&[Ipv4Addr::new(10, 0, 0, 5), lan]),
            Some(Ipv4Addr::new(10, 0, 0, 5)),
            "first RFC1918 wins among equals"
        );
    }

    #[test]
    fn advertised_base_env_url_round_trips_skips_loopback() {
        use std::net::Ipv4Addr;
        let lan = [Ipv4Addr::new(192, 168, 1, 40)];
        assert_eq!(
            advertised_federation_base_from(
                Some("http://10.0.0.9:38471/"),
                None,
                false,
                false,
                None,
                &lan,
            ),
            "http://10.0.0.9:38471"
        );
        assert!(
            !advertised_federation_base_from(
                Some("http://127.0.0.1:38471"),
                None,
                false,
                false,
                None,
                &[],
            )
            .contains("127.0.0.1")
        );
        assert!(
            advertised_federation_base_from(
                Some("http://localhost:38471"),
                None,
                false,
                false,
                None,
                &[],
            )
            .is_empty()
        );
        assert!(
            advertised_federation_base_from(
                Some("https://192.168.1.40:38471"),
                None,
                true,
                false,
                None,
                &[],
            )
            .is_empty(),
            "HTTPS+RFC1918 must not be advertised"
        );
    }

    #[test]
    fn advertised_base_airgap_uses_caddy_port_on_rfc1918() {
        use std::net::Ipv4Addr;
        let ifaces = [
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(192, 168, 1, 40),
        ];
        assert_eq!(
            advertised_federation_base_from(None, None, true, false, Some(60710), &ifaces),
            "http://192.168.1.40:38471"
        );
        assert_eq!(
            advertised_federation_base_from(None, Some(9999), true, false, Some(60710), &ifaces),
            "http://192.168.1.40:9999"
        );
    }

    #[test]
    fn advertised_base_lan_bound_uses_daemon_port_loopback_skipped() {
        use std::net::Ipv4Addr;
        let ifaces = [Ipv4Addr::new(127, 0, 0, 1), Ipv4Addr::new(10, 1, 2, 3)];
        assert_eq!(
            advertised_federation_base_from(None, None, false, true, Some(60710), &ifaces),
            "http://10.1.2.3:60710"
        );
        assert!(
            advertised_federation_base_from(
                None,
                None,
                false,
                false,
                Some(60710),
                &ifaces,
            )
            .is_empty(),
            "loopback-only non-airgap without LAN listen / env stays empty"
        );
        assert!(advertised_federation_base_from(
            None,
            None,
            true,
            false,
            None,
            &[Ipv4Addr::LOCALHOST],
        )
        .is_empty());
    }

    #[test]
    fn advertised_federation_base_env_round_trips_never_loopback() {
        let _lock = HOME_LOCK.lock();
        let lan_url = crate::test_env::EnvVar::set(ADVERTISE_URL_ENV, "http://192.168.1.40:38471");
        let no_port = crate::test_env::EnvVar::remove(ADVERTISE_PORT_ENV);
        let got = advertised_federation_base();
        let loopback_url = crate::test_env::EnvVar::set(ADVERTISE_URL_ENV, "http://127.0.0.1:38471");
        let skipped = advertised_federation_base();
        // Restore in reverse order (LIFO) before asserting, as before.
        drop(loopback_url);
        drop(no_port);
        drop(lan_url);
        assert_eq!(got, "http://192.168.1.40:38471");
        assert!(
            !skipped.contains("127.0.0.1") && !skipped.to_ascii_lowercase().contains("localhost"),
            "must never advertise loopback; got {skipped:?}"
        );
    }

    // ── The zone a bare peer label means (K5 0.47.0 takeover) ──

    /// The zone a bare label means on a box holding a k2.dev primary list:
    /// k2.dev in either of our brands, the box zone in one that isn't.
    fn kept_zone() -> String {
        if crate::brand::IS_OURS { "k2.dev".to_string() } else { crate::hosts::ZONE.to_string() }
    }

    fn pem() -> String {
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("gen key").public_key_pem()
    }

    fn pin(label: &str, sub: &str) -> crate::federation::FederationPeer {
        crate::federation::FederationPeer::pin(label, sub, pem()).expect("pin")
    }

    /// The rule itself: brand k2 always k2.dev; another of our brands the
    /// held list's zone when it is ours, else the build's; a brand that
    /// isn't ours its box zone.
    #[test]
    fn brand_rule_the_peer_label_zone_follows_the_box_s_own_names() {
        let list = |p: &str| names_for_test("zephyr", p, &[p]);
        assert_eq!(peer_label_zone_in(None), crate::hosts::ZONE, "no list: the build's zone");
        assert_eq!(peer_label_zone_in(Some(&names_for_test("zephyr", "k2.dev", &["k2.dev", "k5.dev"]))), kept_zone());
        assert_eq!(peer_label_zone_in(Some(&list("partner.example"))), crate::hosts::ZONE, "a provider's list never moves it");
        match crate::brand::BRAND_ID {
            "k2" => {
                for z in ["k2.dev", "k5.dev", "partner.example"] {
                    assert_eq!(peer_label_zone_in(Some(&list(z))), "k2.dev", "brand k2, a {z} list: unchanged");
                }
                assert_eq!(peer_label_zone_in(None), "k2.dev");
            }
            "k5" => {
                assert_eq!(peer_label_zone_in(None), "k5.dev", "a fresh K5 box: the build's zone");
                assert_eq!(peer_label_zone_in(Some(&list("k5.dev"))), "k5.dev");
                assert_eq!(peer_label_zone_in(Some(&list("k2.dev"))), "k2.dev", "a K5 box that kept its k2.dev names");
            }
            _ => {}
        }
        assert_eq!(peer_label_zone(), crate::hosts::ZONE, "test builds hold no list unless a test does");
        let _held = hold_list_for_test("k2.dev", &["k2.dev", "k5.dev"]);
        assert_eq!(peer_label_zone(), kept_zone());
        assert_eq!(peer_label_suffix(), format!(".{}", kept_zone()));
    }

    /// At a daemon start (memory empty, before any relay refresh) the list
    /// a bare peer label reads is the STORED one: a K5 box that kept its
    /// k2.dev names dials `rosita` as `rosita.k2.dev` from the first dial.
    #[test]
    fn brand_rule_the_peer_label_zone_reads_the_stored_names_before_any_refresh() {
        let Some(other) = crate::hosts::PLATFORM_ZONES.get(1) else {
            assert!(crate::hosts::PLATFORM_ZONE.is_none(), "our brands have two platform zones");
            return; // a brand that isn't ours: no platform zone to keep
        };
        crate::tunnel::test_support::with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            let cfg = crate::tunnel::config::TunnelConfig {
                token: "k2c_peer_zone".to_string(),
                subdomain: "zephyr".to_string(),
                ..Default::default()
            };
            crate::tunnel::config::save(&cfg).expect("save tunnel.json");
            let body = format!(
                r#"{{"names":[{{"zone":"{other}","fqdn":"zephyr.{other}"}}],"primaryZone":"{other}","namesVersion":1,"namesStatus":"ok"}}"#
            );
            assert_eq!(
                crate::tunnel::names::apply_json_for_test(&body, &cfg),
                crate::tunnel::names::ApplyOutcome::Replaced,
                "the names list is stored"
            );
            crate::tunnel::names::reset_for_test(); // a daemon start: the store on disk only
            let held = box_names().expect("the stored list, before any relay refresh");
            assert_eq!(held.primary_zone, *other);
            if crate::hosts::PRIMARY_ZONE != K2_ZONE {
                assert_eq!(peer_label_zone_in(Some(&held)), "k2.dev", "a bare label is under the kept k2.dev zone");
            }
            crate::tunnel::names::reset_for_test();
        });
    }

    /// The zone bare labels mean with no list held: the zone of the box's
    /// own full name when it is paired under one; unknown (`None`) for a
    /// paired bare label in a brand where the list decides; the build's
    /// zone for an unnamed or unpaired box. A list always rules.
    #[test]
    fn brand_rule_with_no_list_a_paired_full_name_gives_the_zone() {
        use crate::tunnel::config::{TunnelConfig, TOKEN_HOME_VAULT};
        let cfg = |sub: &str, token: &str| TunnelConfig { subdomain: sub.into(), token: token.into(), ..Default::default() };
        let ours = crate::brand::IS_OURS;
        assert_eq!(own_name_zone_of(&cfg("alice.k2.dev", "k2c_t")), ours.then_some("k2.dev"));
        assert_eq!(own_name_zone_of(&cfg("Alice.K5.dev", "k2c_t")), ours.then_some("k5.dev"));
        let vaulted = TunnelConfig { subdomain: "alice.k2.dev".into(), token_home: Some(TOKEN_HOME_VAULT.to_string()), ..Default::default() };
        assert_eq!(own_name_zone_of(&vaulted), ours.then_some("k2.dev"), "a token kept in the vault is paired");
        assert_eq!(own_name_zone_of(&cfg("alice.k2.dev", "")), None, "unpaired: no say");
        assert_eq!(own_name_zone_of(&cfg("alice", "k2c_t")), None, "a bare label names no zone");
        assert_eq!(own_name_zone_of(&cfg("alice.example.com", "k2c_t")), None, "not one of our zones");
        assert_eq!(own_name_zone_of(&cfg("a.b.k2.dev", "k2c_t")), None, "not one label");

        let list = names_for_test("zephyr", "k5.dev", &["k5.dev"]);
        let full = cfg("alice.k2.dev", "k2c_t");
        let bare = cfg("alice", "k2c_t");
        let unnamed = TunnelConfig::default();
        assert_eq!(peer_label_zone_for(Some(&list), Some(&full)), Some(peer_label_zone_in(Some(&list))), "a list rules");
        assert_eq!(peer_label_zone_for(None, Some(&unnamed)), Some(crate::hosts::ZONE.to_string()));
        assert_eq!(peer_label_zone_for(None, None), Some(crate::hosts::ZONE.to_string()));
        assert_eq!(peer_label_zone_for(None, Some(&cfg("alice.k2.dev", ""))), Some(crate::hosts::ZONE.to_string()), "unpaired");
        match crate::brand::BRAND_ID {
            "k2" => {
                assert_eq!(peer_label_zone_for(None, Some(&full)), Some("k2.dev".into()));
                assert_eq!(peer_label_zone_for(None, Some(&cfg("alice.k5.dev", "k2c_t"))), Some("k2.dev".into()), "brand k2: always k2.dev");
                assert_eq!(peer_label_zone_for(None, Some(&bare)), Some("k2.dev".into()), "brand k2 never waits");
            }
            "k5" => {
                assert_eq!(peer_label_zone_for(None, Some(&full)), Some("k2.dev".into()), "the box's own name, never the build's k5.dev");
                assert_eq!(peer_label_zone_for(None, Some(&cfg("alice.k5.dev", "k2c_t"))), Some("k5.dev".into()));
                assert_eq!(peer_label_zone_for(None, Some(&bare)), None, "a paired bare label: unknown until its list");
            }
            _ => {}
        }
    }

    /// Astra's case on the dial side: a box paired as `alice.k2.dev` with
    /// no list dials a bare peer `bob` at `bob.k2.dev`. A box paired under
    /// a bare label with no list (brand k5) doesn't know the zone: a typed
    /// full name is kept in full at pairing, and a saved connection never
    /// moves to a bare label's guessed host.
    #[test]
    fn a_full_local_name_dials_bare_peers_in_its_zone_and_an_unknown_zone_writes_nothing() {
        crate::tunnel::test_support::with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            let _own = read_own_config_for_test();
            let save = |sub: &str| {
                crate::tunnel::config::save(&crate::tunnel::config::TunnelConfig {
                    subdomain: sub.into(),
                    token: "k2c_own".into(),
                    ..Default::default()
                })
                .expect("tunnel.json")
            };
            save("alice.k2.dev");
            if crate::brand::IS_OURS {
                assert_eq!(known_peer_label_zone().as_deref(), Some("k2.dev"));
                if !crate::airgap::enabled() {
                    assert_eq!(resolve_peer_base_url("bob", ""), "https://bob.k2.dev", "never the build's zone");
                }
                let (sub, _) = crate::federation::pairing::normalize_pair_routing("bob.k2.dev", "").expect("pair");
                assert_eq!(sub, "bob", "bare: it means k2.dev here");
            }
            // Paired under a bare label, no list yet.
            save("alice");
            let c = crate::db::isolated_test_connection();
            c.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
            c.execute(
                "INSERT INTO workspace_remote_connections (id, source_project_id, remote_addr, host, agent, peer_fingerprint) VALUES ('r1', 'p1', 'r1::bob.k2.dev', 'bob.k2.dev', 'r1', 'fp-b')",
                [],
            )
            .unwrap();
            let host = || -> String { c.query_row("SELECT host FROM workspace_remote_connections WHERE id = 'r1'", [], |r| r.get(0)).unwrap() };
            if crate::hosts::PRIMARY_ZONE != K2_ZONE && crate::brand::IS_OURS {
                assert_eq!(known_peer_label_zone(), None, "unknown until the list");
                let (sub, _) = crate::federation::pairing::normalize_pair_routing("bob.k5.dev", "").expect("pair");
                assert_eq!(sub, "bob.k5.dev", "kept in full, never made bare against a guess");
                assert_eq!(crate::federation::label_zone::repoint_remote_connections(&c, "fp-b", "bob.k2.dev", "bob2").unwrap(), 0);
                assert_eq!(host(), "bob.k2.dev", "no guessed host written");
                // The list arrives: the zone is known again.
                let _list = hold_k2_dev_names_for_test();
                assert_eq!(known_peer_label_zone().as_deref(), Some("k2.dev"));
                assert_eq!(crate::federation::label_zone::repoint_remote_connections(&c, "fp-b", "bob.k2.dev", "bob2").unwrap(), 1);
                assert_eq!(host(), "bob2.k2.dev");
            } else {
                assert!(known_peer_label_zone().is_some(), "one zone: always known");
            }
            crate::tunnel::names::reset_for_test();
        });
    }

    /// A K5 box that took over a K2 install keeps its k2.dev names: a peer
    /// K2 saved by bare label (`rosita`, empty base URL, as in every real
    /// federation-peers.json) is dialed and addressed at `rosita.k2.dev`,
    /// never `rosita.k5.dev`. A peer saved by a full name or a base URL is
    /// dialed exactly as before.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn brand_rule_a_bare_label_peer_is_dialed_in_the_zone_of_the_box_s_own_names() {
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("0"));
        let zone = crate::hosts::ZONE;
        // No list held: the build's zone, as before.
        assert_eq!(resolve_peer_base_url("rosita", ""), format!("https://rosita.{zone}"));
        {
            let _held = hold_list_for_test("k2.dev", &["k2.dev", "k5.dev"]);
            let kept = kept_zone();
            assert_eq!(resolve_peer_base_url("rosita", ""), format!("https://rosita.{kept}"));
            assert_eq!(resolve_peer_base_url(" Rosita ", ""), format!("https://rosita.{kept}"));
            assert_eq!(peer_address_host("rosita", ""), format!("rosita.{kept}"), "agent::rosita.{kept}");
            for full in ["rosita.k2.dev", "rosita.k5.dev", "peer.example.com", "peer.example.com:8443"] {
                assert_eq!(resolve_peer_base_url(full, ""), format!("https://{full}"), "{full}: as given");
                assert_eq!(peer_address_host(full, ""), full, "{full}");
            }
            assert_eq!(resolve_peer_base_url("rosita", "http://192.168.1.5:38471"), "http://192.168.1.5:38471");
            assert_eq!(resolve_peer_base_url("rosita", "https://rosita.k5.dev/"), "https://rosita.k5.dev", "a saved base URL wins");
            if crate::brand::IS_OURS {
                assert_eq!(resolve_peer_base_url("rosita", ""), "https://rosita.k2.dev");
            }
        }
        {
            // A list in k5.dev (a fresh K5 box).
            let _held = hold_list_for_test("k5.dev", &["k5.dev"]);
            let want = if crate::brand::BRAND_ID == "k5" { "k5.dev" } else { zone };
            assert_eq!(resolve_peer_base_url("rosita", ""), format!("https://rosita.{want}"));
        }
        {
            let _held = hold_list_for_test("partner.example", &["partner.example"]);
            assert_eq!(resolve_peer_base_url("rosita", ""), format!("https://rosita.{zone}"), "a provider's list");
        }
        if crate::brand::BRAND_ID == "k2" {
            let _held = hold_list_for_test("k5.dev", &["k5.dev", "k2.dev"]);
            assert_eq!(resolve_peer_base_url("rosita", ""), "https://rosita.k2.dev", "brand k2: byte for byte");
        }
    }

    /// The connection gate on the same box: `agent::rosita.k2.dev` (what
    /// every stored remote connection and every peer of a K2 box says)
    /// routes to the peer saved as `rosita`. A server's label is one
    /// identity in both our zones, so among the paired servers
    /// `agent::rosita.k5.dev` routes to it too, and `zoe.k2.dev` (or `zoe`)
    /// to the peer listed as `zoe.k5.dev`; another label, or a name outside
    /// our zones, never does. By itself (`host_routes_to_peer`, no store)
    /// a peer is only its saved names.
    #[test]
    fn brand_rule_a_k2_dev_address_routes_to_a_bare_label_peer_on_a_box_that_kept_k2_dev() {
        if !crate::brand::IS_OURS {
            return; // a brand that isn't ours never takes a k2.dev list as its own
        }
        let _held = hold_list_for_test("k2.dev", &["k2.dev", "k5.dev"]);
        let among = |h: &str, p: &crate::federation::FederationPeer| {
            crate::connections::host_routes_to_peer_among(h, p, std::slice::from_ref(p))
        };
        let by_label = pin("rosita", "rosita");
        for h in ["rosita.k2.dev", "ROSITA.K2.DEV", "rosita", "rosita.k2.dev.k2.dev", " rosita.k2.dev "] {
            assert!(crate::connections::host_routes_to_peer(h, &by_label), "{h}");
            assert!(among(h, &by_label), "{h}");
        }
        assert!(among("rosita.k5.dev", &by_label), "its label in our other zone");
        assert!(!crate::connections::host_routes_to_peer("rosita.k5.dev", &by_label), "alone: saved names only");
        for h in ["other.k2.dev", "other.k5.dev", "rosita.example.com", "rositax.k2.dev"] {
            assert!(!among(h, &by_label), "{h}: not that peer");
        }
        let by_k5_name = pin("zoe", "zoe.k5.dev");
        for h in ["zoe.k5.dev", "zoe.k2.dev", "zoe", "ZOE.K2.DEV"] {
            assert!(among(h, &by_k5_name), "{h}: one label, both zones");
        }
        assert!(!among("zoe.example.com", &by_k5_name));
        let by_k2_name = pin("teammate", "rosita.k2.dev");
        assert!(crate::connections::host_routes_to_peer("rosita.k2.dev", &by_k2_name), "a full k2.dev name, as before");
        assert!(crate::connections::host_routes_to_peer("rosita", &by_k2_name));
        let mut by_url = pin("teammate", "teammate");
        by_url.base_url = "https://box9.k5.dev".to_string();
        assert!(crate::connections::host_routes_to_peer("box9.k5.dev", &by_url), "a saved base URL's host");
        assert!(among("box9.k2.dev", &by_url), "its base URL's label in our other zone");
        assert!(!among("teammate.k5.dev", &by_url), "a peer with a base URL is found by that, not its subdomain");
        let mut by_lan = pin("teammate", "teammate");
        by_lan.base_url = "http://10.0.0.9:8443".to_string();
        assert!(!among("10.0.0.9.k2.dev", &by_lan), "a LAN host never aliases");
    }

    /// NEON's review of the first cut (fail-first, all brands): the label
    /// in our other zone never overrides a peer saved under the name typed
    /// (even one `keep` refuses: a Blocked `x.k2.dev` never falls through
    /// to a Trusted `x.k5.dev`), never comes from a peer's display label,
    /// never reaches a LAN, IP or custom-domain peer, and two servers by one
    /// label are refused; the same server listed twice is still found.
    #[test]
    fn brand_rule_the_label_alias_never_beats_a_saved_name_a_display_label_a_lan_peer_or_two_servers() {
        use crate::federation::{FederationPeer, PeerTrust};
        fn peer(fp: &str, sub: &str, label: &str, base: &str, trust: PeerTrust) -> FederationPeer {
            let mut p = pin(label, sub);
            p.fingerprint = fp.into();
            p.base_url = base.into();
            p.trust = trust;
            p
        }
        fn exact(host: &str) -> impl Fn(&FederationPeer) -> bool + '_ {
            move |p: &FederationPeer| p.subdomain.eq_ignore_ascii_case(host)
        }
        let trusted = |p: &FederationPeer| p.trust == PeerTrust::Trusted;
        let find = |peers: &[FederationPeer], host: &str| {
            find_peer_for_host(peers, host, trusted, exact(host)).map(|p| p.fingerprint.clone())
        };
        let ours = crate::brand::IS_OURS;

        // P0-1: an exact peer that keep refuses is the answer (none); the
        // alias is never tried.
        for exact_trust in [PeerTrust::Blocked, PeerTrust::Pending] {
            let peers = vec![
                peer("fp-exact", "alice.k2.dev", "a", "", exact_trust),
                peer("fp-alias", "alice.k5.dev", "b", "", PeerTrust::Trusted),
            ];
            assert_eq!(find(peers.as_slice(), "alice.k2.dev"), None, "{exact_trust:?}: never the Trusted alias");
            assert_eq!(find(peers.as_slice(), "alice.k5.dev").as_deref(), Some("fp-alias"), "its own exact name");
        }

        // P0-2: a display label is peer text, never an alias.
        let evil = vec![peer("fp-evil", "evil.k5.dev", "carol", "", PeerTrust::Trusted)];
        for h in ["carol.k2.dev", "carol.k5.dev", "carol"] {
            assert_eq!(find(evil.as_slice(), h), None, "{h}: a display label");
            assert!(!peer_label_alias_matches(&evil[0], h), "{h}");
        }
        assert_eq!(find(evil.as_slice(), "evil.k2.dev"), ours.then(|| "fp-evil".to_string()), "its saved name aliases");

        // P1-1: a LAN, IP or custom-domain peer is found only as saved.
        let lan = vec![
            peer("fp-lan", "lan", "lan", "http://10.0.0.9:8443", PeerTrust::Trusted),
            peer("fp-mini", "mini", "mini", "http://macmini", PeerTrust::Trusted),
            peer("fp-corp", "corp", "corp", "https://corp.example.com", PeerTrust::Trusted),
        ];
        for h in ["lan.k2.dev", "lan.k5.dev", "macmini.k2.dev", "mini.k5.dev", "corp.k2.dev", "corp.k5.dev"] {
            assert_eq!(find(lan.as_slice(), h), None, "{h}: never a LAN or custom-domain peer by label");
        }
        for p in &lan {
            assert_eq!(peer_alias_label(p), None, "{}", p.base_url);
        }
        let boxed = vec![peer("fp-box9", "teammate", "t", "https://box9.k5.dev", PeerTrust::Trusted)];
        assert_eq!(find(boxed.as_slice(), "box9.k2.dev"), ours.then(|| "fp-box9".to_string()), "a base URL in our zones");
        assert_eq!(find(boxed.as_slice(), "teammate.k2.dev"), None, "not by its subdomain when it has a base URL");

        // P1-2: two servers by one label are refused, whichever is first;
        // one server listed twice is found.
        let twins = vec![
            peer("fp-1", "twin.k5.dev", "x", "", PeerTrust::Trusted),
            peer("fp-2", "y", "y", "https://twin.k5.dev", PeerTrust::Trusted),
        ];
        assert_eq!(find(twins.as_slice(), "twin.k2.dev"), None, "two servers by one label");
        let rev: Vec<FederationPeer> = twins.iter().rev().cloned().collect();
        assert_eq!(find(rev.as_slice(), "twin.k2.dev"), None, "either order");
        let once = vec![
            peer("fp-1", "twin.k5.dev", "x", "", PeerTrust::Trusted),
            peer("fp-1", "twin", "x", "", PeerTrust::Trusted),
        ];
        assert_eq!(find(once.as_slice(), "twin.k2.dev"), ours.then(|| "fp-1".to_string()), "one server, two rows");
        // Two servers saved under the same name (Astra): refused whatever
        // keep says and whichever is first, never a pick; the label in our
        // other zone is then never tried.
        let exact_twins = vec![
            peer("fp-1", "alice.k2.dev", "x", "", PeerTrust::Trusted),
            peer("fp-2", "alice.k2.dev", "y", "", PeerTrust::Blocked),
            peer("fp-3", "alice.k5.dev", "z", "", PeerTrust::Trusted),
        ];
        for keep_all in [true, false] {
            let pick = pick_peer_for_host(&exact_twins, "alice.k2.dev", |p| keep_all || p.trust == PeerTrust::Trusted, exact("alice.k2.dev"));
            let hits = match pick {
                PeerPick::Ambiguous(hits) => hits,
                other => panic!("ambiguous, got {other:?}"),
            };
            let fps: Vec<&str> = hits.iter().map(|p| p.fingerprint.as_str()).collect();
            assert_eq!(fps, ["fp-1", "fp-2"], "the servers under that name, in store order");
        }
        assert_eq!(find(exact_twins.as_slice(), "alice.k2.dev"), None);
        // The roster scope (CA6): an alias never claims a row another
        // peer owns by name.
        let a = peer("fp-a", "alice.k2.dev", "a", "", PeerTrust::Trusted);
        let b = peer("fp-b", "alice.k5.dev", "b", "", PeerTrust::Trusted);
        let both = vec![a.clone(), b.clone()];
        assert!(!crate::connections::host_routes_to_peer_among("alice.k2.dev", &b, &both), "a's row, never b's");
        assert!(crate::connections::host_routes_to_peer_among("alice.k2.dev", &a, &both));
        assert_eq!(
            crate::connections::host_routes_to_peer_among("alice.k2.dev", &b, std::slice::from_ref(&b)),
            ours,
            "alone, b is found by its label"
        );
    }

    /// A K5 box that took over a K2 install lists its peers in k5.dev
    /// while every saved address says k2.dev: a typed `peer.k2.dev`,
    /// `peer.k5.dev` or `peer` finds the peer, another label doesn't, and
    /// the exact match wins over an alias. A brand that isn't ours never
    /// aliases our zones. Every brand, every list.
    #[test]
    fn brand_rule_a_switched_peer_store_finds_a_peer_by_its_label_in_either_of_our_zones() {
        let mut moved = pin("team-a", "alice.k5.dev");
        moved.fingerprint = "fp-moved".into();
        let mut kept = pin("team-b", "bob");
        kept.fingerprint = "fp-kept".into();
        let mut lan = pin("team-c", "lan");
        lan.fingerprint = "fp-lan".into();
        lan.base_url = "http://10.0.0.9:8443".into();
        let peers = vec![moved, kept, lan];
        fn exact(host: &str) -> impl Fn(&crate::federation::FederationPeer) -> bool + '_ {
            move |p: &crate::federation::FederationPeer| p.subdomain == host || p.fingerprint == host
        }
        let find = |host: &str| find_peer_for_host(&peers, host, |_| true, exact(host)).map(|p| p.fingerprint.clone());
        if crate::brand::IS_OURS {
            for h in ["alice.k2.dev", "alice.k5.dev", "alice", "ALICE.K2.DEV", "alice.k2.dev.k2.dev"] {
                assert_eq!(find(h).as_deref(), Some("fp-moved"), "{h}");
            }
            for h in ["bob.k2.dev", "bob.k5.dev", "bob"] {
                assert_eq!(find(h).as_deref(), Some("fp-kept"), "{h}");
            }
        } else {
            for h in ["alice.k2.dev", "alice", "bob.k2.dev", "bob.k5.dev"] {
                assert_eq!(find(h), None, "{h}: a brand that isn't ours never aliases our zones");
            }
            assert_eq!(find("alice.k5.dev").as_deref(), Some("fp-moved"), "the name as saved, as before");
        }
        for h in ["carol.k2.dev", "carol.k5.dev", "carol", "alicex.k2.dev", "alice.example.com", "10.0.0.9", "lan.k5.dev.example"] {
            assert_eq!(find(h), None, "{h}: not a paired server");
        }
        let mut twin = pin("team-d", "alice.k2.dev");
        twin.fingerprint = "fp-twin".into();
        let both = vec![peers[0].clone(), twin];
        let pick = |host: &str| find_peer_for_host(&both, host, |_| true, exact(host)).map(|p| p.fingerprint.clone());
        assert_eq!(pick("alice.k2.dev").as_deref(), Some("fp-twin"), "the exact name wins over an alias");
        assert_eq!(pick("alice.k5.dev").as_deref(), Some("fp-moved"), "the exact name wins over an alias");
        let only_trusted = find_peer_for_host(&peers, "alice.k2.dev", |p| p.fingerprint != "fp-moved", exact("alice.k2.dev"));
        assert!(only_trusted.is_none(), "keep filters the alias pass too");
    }

    /// Pairing a NEW peer on a box that kept its k2.dev names: a k2.dev
    /// name is saved as its bare label (dialed back at k2.dev), a k5.dev
    /// name is saved in full (dialed as given), a doubled zone collapses.
    /// Through the v1 request and the v2 respond step (what pins a new peer).
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn brand_rule_pairing_a_new_peer_saves_a_label_only_in_the_zone_of_the_box_s_own_names() {
        if !crate::brand::IS_OURS {
            return;
        }
        let _lock = HOME_LOCK.lock();
        let _env = AirgapEnv::set(Some("0"));
        let _held = hold_list_for_test("k2.dev", &["k2.dev", "k5.dev"]);
        use crate::federation::pairing::normalize_pair_routing;
        for (typed, saved, dial) in [
            ("rosita", "rosita", "https://rosita.k2.dev"),
            ("rosita.k2.dev", "rosita", "https://rosita.k2.dev"),
            ("ROSITA.k2.dev.k2.dev", "rosita", "https://rosita.k2.dev"),
            ("acme.k5.dev", "acme.k5.dev", "https://acme.k5.dev"),
            ("acme.k5.dev.k5.dev", "acme.k5.dev", "https://acme.k5.dev"),
        ] {
            let (sub, url) = normalize_pair_routing(typed, "").unwrap_or_else(|e| panic!("{typed}: {e}"));
            assert_eq!((sub.as_str(), url.as_str()), (saved, ""), "{typed}");
            assert_eq!(resolve_peer_base_url(&sub, &url), dial, "{typed}");

            let mut store = crate::federation::PeerStore::default();
            let req = crate::federation::PairRequest {
                label: "peer".into(),
                subdomain: typed.into(),
                base_url: String::new(),
                public_key_pem: pem(),
            };
            let out = crate::federation::apply_pair_request(&mut store, &req, "local-fp").expect("v1 pair request");
            assert_eq!(store.get(&out.fingerprint).expect("pinned").subdomain, saved, "v1 {typed}");

            let a = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("gen key");
            let offer = crate::federation::pairing_v2::init(&a.public_key_pem(), "peer", typed, "", chrono::Utc::now())
                .unwrap_or_else(|e| panic!("init {typed}: {e}"));
            let mut store = crate::federation::PeerStore::default();
            crate::federation::pairing_v2::respond(&mut store, &offer, &pem(), "me", "zephyr", "", chrono::Utc::now())
                .unwrap_or_else(|e| panic!("respond {typed}: {e}"));
            let pinned = store.get(&offer.fingerprint).expect("v2 pinned");
            assert_eq!(pinned.subdomain, saved, "v2 {typed}");
            assert_eq!(resolve_peer_base_url(&pinned.subdomain, &pinned.base_url), dial, "v2 {typed}");
        }
        let (sub, url) = normalize_pair_routing("rosita.k2.dev", "http://192.168.1.5:38471").expect("with a LAN URL");
        assert_eq!((sub.as_str(), url.as_str()), ("rosita", "http://192.168.1.5:38471"));
    }
}
