//! The daemon's outbound HTTP gate (`prd-k2-vault-v1.md` KV18, VS5).
//!
//! One place that decides whether the daemon may open a connection to a
//! destination, and builds the client that does it:
//!
//! - **Air-gap.** Under air-gap ([`k2_core::airgap::enabled`]) only an
//!   allowlisted IP literal in a private/LAN range may be reached. Host
//!   names are refused before any DNS lookup, with code `airgap`.
//! - **Resolve once, vet, pin.** A host name is resolved once; every
//!   address is refused if it's loopback, private, link-local, metadata,
//!   CGNAT, multicast, reserved ([`k2_vault::hosts::is_blocked_ip`]) or one
//!   of this box's own interface addresses. The client is then pinned to
//!   the vetted addresses and has no other resolver, so a second lookup
//!   can't return something else. SNI and certificate checks still use the
//!   host name from the URL.
//! - **Client shape.** rustls, TLS ≥ 1.2, built-in roots, no option to
//!   accept invalid certificates; `*_PROXY` env ignored; no automatic
//!   redirects (callers decide); no automatic decompression (callers ask
//!   for `identity` and decode themselves); timeouts always set; a default
//!   `User-Agent` ([`USER_AGENT`]) that a request's own header replaces
//!   (GitHub and other APIs refuse requests without one).
//!
//! Vault fetch is the first user. Other outbound clients move here later.
//! Errors carry only fixed text and the host, never a path or query.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use k2_vault::hosts::{canonical_ip, is_blocked_ip, is_lan_ip};

/// The default `User-Agent` on every egress client:
/// `<names.short without spaces>/<version> (+<links.site>)` from the brand
/// file ("K2/<version> (+https://k2.dev)" in brand k2). Some APIs (GitHub)
/// answer 403 to a request without one. A header set on the request (a
/// source's own `User-Agent`, an LLM CLI's through the proxy) wins.
pub const USER_AGENT: &str = match std::str::from_utf8(&UA_BYTES) {
    Ok(ua) => ua,
    Err(_) => panic!("the User-Agent is not UTF-8"),
};

/// The User-Agent's parts; the first loses its spaces.
const UA_PARTS: [&str; 5] = [k2_core::brand::SHORT_NAME, "/", env!("CARGO_PKG_VERSION"), " (+", k2_core::brand::PUBLIC_SITE];

/// Its length: the parts less the first part's spaces, and the `)`.
const UA_LEN: usize = {
    let mut n = 1;
    let mut i = 0;
    while i < UA_PARTS.len() {
        let b = UA_PARTS[i].as_bytes();
        let mut j = 0;
        while j < b.len() {
            if !(i == 0 && b[j] == b' ') {
                n += 1;
            }
            j += 1;
        }
        i += 1;
    }
    n
};

const UA_BYTES: [u8; UA_LEN] = {
    let mut out = [0u8; UA_LEN];
    let mut n = 0;
    let mut i = 0;
    while i < UA_PARTS.len() {
        let b = UA_PARTS[i].as_bytes();
        let mut j = 0;
        while j < b.len() {
            if !(i == 0 && b[j] == b' ') {
                out[n] = b[j];
                n += 1;
            }
            j += 1;
        }
        i += 1;
    }
    out[n] = b')';
    out
};

/// Who is asking. Sets the connect timeout and the log label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// `k2 vault fetch` (§9.2).
    VaultFetch,
    /// The vault's loopback proxy for LLM CLIs and SDKs (§9.3).
    VaultProxy,
    /// Garden v3 data sources (contract-sources-v1 §10): the poller and
    /// Try. A label only; the source's timeout and size ride `FetchSpec`.
    Source,
    /// Which account an LLM sign-in belongs to (Claude
    /// `/api/oauth/profile`), asked during a token switch. Short: a slow
    /// answer means "can't tell", never a wait.
    LlmAccountCheck,
    /// 0.46.0 App grace: an App calling an outside API through K2 with a
    /// secret granted to its service, by name (`/v1/apps/<id>/fetch`).
    AppFetch,
    /// A guarded App's egress proxy (`prd-k2-app-runtime-v1` S15, AR16):
    /// the App's CONNECT / plain-HTTP requests, after its own allowlist.
    /// The proxy dials raw TCP to the vetted, pinned addresses
    /// ([`Destination::socket_addrs`]); it never builds an HTTP client and
    /// never handles keys (those go through the vault key proxy).
    AppEgress,
    /// The Supabase-compatible layer's issuer key fetch (`k2 app identity`):
    /// an issuer's JWKS, for verifying the App's phone sign-ins (0.46.18).
    AppIdentityKeys,
    /// `k2 app storage import`: a Supabase project's storage API, the
    /// buckets, object lists and bytes (0.46.18).
    AppStorageImport,
    /// Link previews (`prd-link-previews-v1` §4): a page head and its
    /// picture, fetched once for the sender. Short: a slow site gets no
    /// preview, never a wait.
    LinkPreview,
}

impl Purpose {
    pub fn label(self) -> &'static str {
        match self {
            Purpose::VaultFetch => "vault-fetch",
            Purpose::VaultProxy => "vault-proxy",
            Purpose::Source => "source",
            Purpose::LlmAccountCheck => "llm-account-check",
            Purpose::AppFetch => "app-fetch",
            Purpose::AppEgress => "app-egress",
            Purpose::AppIdentityKeys => "app-identity-keys",
            Purpose::AppStorageImport => "app-storage-import",
            Purpose::LinkPreview => "link-preview",
        }
    }

    pub fn connect_timeout(self) -> Duration {
        match self {
            Purpose::VaultFetch | Purpose::VaultProxy | Purpose::Source | Purpose::AppFetch | Purpose::AppEgress | Purpose::AppIdentityKeys => {
                Duration::from_secs(10)
            }
            Purpose::AppStorageImport => Duration::from_secs(15),
            Purpose::LlmAccountCheck | Purpose::LinkPreview => Duration::from_secs(3),
        }
    }
}

/// A refusal or failure from the gate. `hint` never holds a URL path,
/// query or header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressError {
    pub code: &'static str,
    pub status: u16,
    pub hint: String,
}

impl EgressError {
    fn new(code: &'static str, status: u16, hint: impl Into<String>) -> Self {
        Self { code, status, hint: hint.into() }
    }
}

impl std::fmt::Display for EgressError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.hint)
    }
}

impl std::error::Error for EgressError {}

impl From<EgressError> for k2_vault::VaultError {
    fn from(e: EgressError) -> Self {
        k2_vault::VaultError::new(e.code, e.status, e.hint)
    }
}

/// A destination that passed the gate. Built only by [`Destination::vet`]
/// (or the test constructor), so a client can't be made for an unvetted
/// address.
#[derive(Debug, Clone)]
pub struct Destination {
    /// The URL's host as reqwest sees it (lowercase A-label; IPv6 in
    /// brackets).
    host: String,
    kind: DestKind,
}

#[derive(Debug, Clone)]
enum DestKind {
    /// The URL names an IP; no lookup happens.
    IpLiteral(IpAddr),
    /// The URL names a host; the connection goes only to these addresses.
    Pinned(Vec<SocketAddr>),
}

fn host_only(url: &url::Url) -> String {
    url.host_str().unwrap_or("").to_string()
}

impl Destination {
    /// Run the gate for `url`.
    ///
    /// `ip_literal_allowlisted`: the caller's policy named this exact IP
    /// (for the vault, an exact-IP site pattern). Only then may an IP
    /// literal in a blocked range be reached, and only then is an IP
    /// literal allowed under air-gap.
    pub fn vet(url: &url::Url, ip_literal_allowlisted: bool) -> Result<Destination, EgressError> {
        Destination::vet_with_lookup(url, ip_literal_allowlisted, &system_lookup)
    }

    /// [`Destination::vet`] for callers that must never wait on the system
    /// resolver (it has no timeout): the lookup runs on a helper thread
    /// under `lookup.wait`, and a stuck one is abandoned with `timeout`
    /// (504). The helper keeps `lookup.hold` (the caller's fetch slot)
    /// until the OS lookup returns. No IP-literal allowance, and every
    /// address in `refuse` (the box's known public IPs, which a NAT keeps
    /// off its interfaces) is refused like an own address. Air-gap first,
    /// every answer vetted, the result pinned, exactly as [`Destination::vet`].
    pub fn vet_bounded(url: &url::Url, lookup: &BoundedLookup, refuse: &[IpAddr]) -> Result<Destination, EgressError> {
        let run = |host: &str, port: u16| bounded_lookup(&lookup.resolver, &lookup.hold, host, port, lookup.wait);
        let d = Destination::vet_with_lookup(url, false, &run)?;
        let hit = match &d.kind {
            DestKind::IpLiteral(ip) => refuse.contains(ip),
            DestKind::Pinned(addrs) => addrs.iter().any(|a| refuse.contains(&canonical_ip(a.ip()))),
        };
        if hit {
            return Err(blocked(&d.host));
        }
        Ok(d)
    }

    fn vet_with_lookup(url: &url::Url, ip_literal_allowlisted: bool, lookup: Lookup<'_>) -> Result<Destination, EgressError> {
        let host = host_only(url);
        let port = url
            .port_or_known_default()
            .ok_or_else(|| EgressError::new("bad_host", 400, "URL has no port"))?;
        let literal = match url.host() {
            Some(url::Host::Ipv4(v4)) => Some(IpAddr::V4(v4)),
            Some(url::Host::Ipv6(v6)) => Some(canonical_ip(IpAddr::V6(v6))),
            Some(url::Host::Domain(_)) => None,
            None => return Err(EgressError::new("bad_host", 400, "URL has no host")),
        };

        // Air-gap first: a name under air-gap is refused before any lookup.
        check_airgap(literal, ip_literal_allowlisted, &host)?;

        if let Some(ip) = literal {
            if is_blocked_ip(ip) && !ip_literal_allowlisted {
                return Err(blocked(&host));
            }
            return Ok(Destination { host, kind: DestKind::IpLiteral(ip) });
        }

        #[cfg(test)]
        let pinned = test_dns::lookup(&host, port);
        #[cfg(not(test))]
        let pinned: Option<(Vec<SocketAddr>, bool, bool)> = None;
        let (addrs, skip_range, skip_own) = match pinned {
            Some(p) => p,
            None => {
                #[cfg(test)]
                test_dns::count_lookup();
                let addrs = lookup(&host, port).map_err(|e| match e {
                    LookupError::Failed => EgressError::new("upstream_error", 502, format!("couldn't resolve {host}")),
                    LookupError::TimedOut => EgressError::new("timeout", 504, format!("looking up {host} took too long")),
                })?;
                (addrs, false, false)
            }
        };
        if addrs.is_empty() {
            return Err(EgressError::new("upstream_error", 502, format!("couldn't resolve {host}")));
        }
        let own = own_addresses();
        for a in &addrs {
            let ip = canonical_ip(a.ip());
            if (is_blocked_ip(ip) && !skip_range) || (own.contains(&ip) && !skip_own) {
                return Err(blocked(&host));
            }
        }
        Ok(Destination { host, kind: DestKind::Pinned(addrs) })
    }

    /// Test-only: a host name pinned to given addresses, skipping DNS and
    /// the range check (the fake upstream lives on loopback).
    #[cfg(test)]
    pub(crate) fn pinned_for_test(host: &str, addrs: Vec<SocketAddr>) -> Destination {
        Destination { host: host.to_string(), kind: DestKind::Pinned(addrs) }
    }

    // Unused in the binary's test build too (only the lib's tests may
    // read it), so the allow is unconditional.
    #[allow(dead_code)]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The addresses the connection may use (empty for an IP literal).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn pinned(&self) -> &[SocketAddr] {
        match &self.kind {
            DestKind::Pinned(a) => a,
            DestKind::IpLiteral(_) => &[],
        }
    }

    fn literal(&self) -> Option<IpAddr> {
        match &self.kind {
            DestKind::IpLiteral(ip) => Some(*ip),
            DestKind::Pinned(_) => None,
        }
    }

    /// Every address a raw connection may use: the pins, or the literal on
    /// `port`. Re-checks air-gap (it may have turned on since the vet).
    pub fn socket_addrs(&self, port: u16) -> Result<Vec<SocketAddr>, EgressError> {
        recheck(self)?;
        Ok(match &self.kind {
            DestKind::IpLiteral(ip) => vec![SocketAddr::new(*ip, port)],
            DestKind::Pinned(a) => a.clone(),
        })
    }
}

/// Why a host name lookup gave no addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupError {
    /// The name didn't resolve.
    Failed,
    /// The caller's deadline passed first (`timeout`, 504).
    TimedOut,
}

/// A host name lookup: `(host, port)` to every address it resolves to.
pub type Lookup<'a> = &'a dyn Fn(&str, u16) -> Result<Vec<SocketAddr>, LookupError>;

/// The system resolver, as [`Destination::vet`] has always used it.
pub fn system_lookup(host: &str, port: u16) -> Result<Vec<SocketAddr>, LookupError> {
    (host, port).to_socket_addrs().map(|a| a.collect()).map_err(|_| LookupError::Failed)
}

/// A resolver a helper thread can run ([`Destination::vet_bounded`]).
pub type Resolver = Arc<dyn Fn(&str, u16) -> Result<Vec<SocketAddr>, LookupError> + Send + Sync>;

/// How [`Destination::vet_bounded`] looks a name up.
pub struct BoundedLookup {
    pub resolver: Resolver,
    /// The longest wait for an answer.
    pub wait: Duration,
    /// Held by the helper thread until its lookup returns (a fetch slot),
    /// so abandoned lookups stay counted against the caller's limit.
    pub hold: Arc<dyn Send + Sync>,
}

/// Run `resolver` on a helper thread and wait at most `wait`.
///
/// Test DNS pins (`test_dns`) are answered on the calling thread before
/// this runs, so a pinned name never reaches a resolver; the helper also
/// gets a copy of the caller's pins, so a resolver that consults them sees
/// the same answers.
fn bounded_lookup(resolver: &Resolver, hold: &Arc<dyn Send + Sync>, host: &str, port: u16, wait: Duration) -> Result<Vec<SocketAddr>, LookupError> {
    if wait.is_zero() {
        return Err(LookupError::TimedOut);
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let resolver = resolver.clone();
    let held = hold.clone();
    let name = host.to_string();
    #[cfg(test)]
    let pins = test_dns::snapshot();
    let spawned = std::thread::Builder::new().name("k2-egress-dns".into()).spawn(move || {
        #[cfg(test)]
        let _pins = test_dns::install(pins);
        let out = resolver(&name, port);
        let _ = tx.send(out);
        drop(held);
    });
    if spawned.is_err() {
        return Err(LookupError::Failed);
    }
    match rx.recv_timeout(wait) {
        Ok(r) => r,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(LookupError::TimedOut),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(LookupError::Failed),
    }
}

/// Run the gate for a bare `host:port` (a CONNECT target). `host` is a
/// name or an IP literal (IPv6 without brackets). No IP-literal allowance:
/// private, loopback, metadata and own addresses are always refused.
pub fn vet_host_port(host: &str, port: u16) -> Result<Destination, EgressError> {
    let h = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let url = url::Url::parse(&format!("https://{h}:{port}/")).map_err(|_| EgressError::new("bad_host", 400, "not a host name"))?;
    if url.port_or_known_default() != Some(port) {
        return Err(EgressError::new("bad_host", 400, "port mismatch"));
    }
    Destination::vet(&url, false)
}

fn blocked(host: &str) -> EgressError {
    EgressError::new(
        "address_not_allowed",
        403,
        format!("{host} points at a private or local address; only an exact IP site can reach those"),
    )
}

fn check_airgap(literal: Option<IpAddr>, ip_literal_allowlisted: bool, host: &str) -> Result<(), EgressError> {
    if !k2_core::airgap::enabled() {
        return Ok(());
    }
    // `is_lan_ip`, not `is_blocked_ip`: the block list grows (6to4, Teredo,
    // NAT64 …) and every widening there must tighten, never loosen, air-gap.
    match literal {
        Some(ip) if ip_literal_allowlisted && is_lan_ip(ip) => Ok(()),
        _ => Err(EgressError::new(
            "airgap",
            403,
            format!("air-gap is on; {host} is outside this network (only exact LAN IP sites can be reached)"),
        )),
    }
}

/// Build the client for one vetted destination. Re-checks air-gap.
pub fn client(purpose: Purpose, dest: &Destination, timeout: Duration) -> Result<reqwest::blocking::Client, EgressError> {
    check_airgap(dest.literal(), dest.literal().is_some(), &dest.host)?;
    if timeout.is_zero() {
        return Err(EgressError::new("upstream_error", 504, format!("timed out talking to {}", dest.host)));
    }
    let mut b = reqwest::blocking::Client::builder()
        .use_rustls_tls()
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .tls_built_in_root_certs(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .user_agent(USER_AGENT)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .pool_max_idle_per_host(0)
        .connect_timeout(purpose.connect_timeout().min(timeout))
        .timeout(timeout)
        // No resolver except the pins below: a name that isn't pinned
        // fails instead of falling back to a fresh lookup.
        .dns_resolver(Arc::new(NoLookup));
    if let DestKind::Pinned(addrs) = &dest.kind {
        b = b.resolve_to_addrs(&dest.host, addrs);
    }
    #[cfg(test)]
    {
        for c in TEST_ROOTS.with(|r| r.borrow().clone()) {
            b = b.add_root_certificate(c);
        }
    }
    b.build()
        .map_err(|_| EgressError::new("egress_unavailable", 500, format!("couldn't set up a {} client", purpose.label())))
}

/// Re-run the air-gap check for a destination a cached client still
/// points at (air-gap may have turned on since it was vetted).
pub fn recheck(dest: &Destination) -> Result<(), EgressError> {
    check_airgap(dest.literal(), dest.literal().is_some(), &dest.host)
}

/// The async client for one vetted destination, for streamed responses
/// (the proxy). Same shape as [`client`]; instead of a total timeout it has
/// an idle timeout between reads (`read_idle`), so a long generation keeps
/// streaming while a stalled upstream still ends. Keeps a small pool to
/// the pinned addresses.
pub fn async_client(purpose: Purpose, dest: &Destination, read_idle: Duration) -> Result<reqwest::Client, EgressError> {
    check_airgap(dest.literal(), dest.literal().is_some(), &dest.host)?;
    if read_idle.is_zero() {
        return Err(EgressError::new("upstream_error", 504, format!("timed out talking to {}", dest.host)));
    }
    let mut b = reqwest::Client::builder()
        .use_rustls_tls()
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .tls_built_in_root_certs(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .user_agent(USER_AGENT)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .pool_max_idle_per_host(8)
        .pool_idle_timeout(Duration::from_secs(60))
        .connect_timeout(purpose.connect_timeout())
        .read_timeout(read_idle)
        .dns_resolver(Arc::new(NoLookup));
    if let DestKind::Pinned(addrs) = &dest.kind {
        b = b.resolve_to_addrs(&dest.host, addrs);
    }
    #[cfg(test)]
    {
        for c in TEST_ROOTS.with(|r| r.borrow().clone()) {
            b = b.add_root_certificate(c);
        }
    }
    b.build()
        .map_err(|_| EgressError::new("egress_unavailable", 500, format!("couldn't set up a {} client", purpose.label())))
}

/// The resolver behind the pins: refuses every name.
struct NoLookup;

impl reqwest::dns::Resolve for NoLookup {
    fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(std::future::ready(Err::<reqwest::dns::Addrs, _>("no lookup outside the egress pins".into())))
    }
}

/// This box's own interface addresses (VS5: a public name must not
/// resolve back to the box itself).
pub fn own_addresses() -> Vec<IpAddr> {
    #[cfg(unix)]
    {
        let mut out = Vec::new();
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills `head` with a list we free below; we
        // only read sockaddr fields whose family we checked.
        unsafe {
            if libc::getifaddrs(&mut head) != 0 {
                return out;
            }
            let mut cur = head;
            while !cur.is_null() {
                let sa = (*cur).ifa_addr;
                if !sa.is_null() {
                    match (*sa).sa_family as i32 {
                        libc::AF_INET => {
                            let sin = &*(sa as *const libc::sockaddr_in);
                            out.push(IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr))));
                        }
                        libc::AF_INET6 => {
                            let sin6 = &*(sa as *const libc::sockaddr_in6);
                            out.push(canonical_ip(IpAddr::V6(std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr))));
                        }
                        _ => {}
                    }
                }
                cur = (*cur).ifa_next;
            }
            libc::freeifaddrs(head);
        }
        out
    }
    // Windows: every unicast address of every adapter (the loopback
    // pseudo-interface included), from GetAdaptersAddresses.
    #[cfg(windows)]
    {
        windows_own_addresses()
    }
    #[cfg(not(any(unix, windows)))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn windows_own_addresses() -> Vec<IpAddr> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6};
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut out = Vec::new();
    let mut len: u32 = 16 * 1024;
    for _ in 0..4 {
        // u64 words keep the buffer aligned for IP_ADAPTER_ADDRESSES_LH.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let head = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        // SAFETY: `buf` holds `len` bytes; the call fills a linked list
        // that lives inside it, read below while `buf` is alive.
        let rc = unsafe { GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), head, &mut len) };
        if rc == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if rc != NO_ERROR {
            return out;
        }
        // SAFETY: walking the list GetAdaptersAddresses wrote into `buf`;
        // each sockaddr is read as the family it says it is.
        unsafe {
            let mut a = head;
            while !a.is_null() {
                let mut u = (*a).FirstUnicastAddress;
                while !u.is_null() {
                    let sa = (*u).Address.lpSockaddr;
                    if !sa.is_null() {
                        match (*sa).sa_family {
                            AF_INET => {
                                let sin = &*(sa as *const SOCKADDR_IN);
                                out.push(IpAddr::V4(std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr))));
                            }
                            AF_INET6 => {
                                let sin6 = &*(sa as *const SOCKADDR_IN6);
                                out.push(canonical_ip(IpAddr::V6(std::net::Ipv6Addr::from(sin6.sin6_addr.u.Byte))));
                            }
                            _ => {}
                        }
                    }
                    u = (*u).Next;
                }
                a = (*a).Next;
            }
        }
        return out;
    }
    out
}

/// The User-Agent is the brand's short name less its spaces, the version
/// and the site, in any brand; brand k2's bytes are what they were.
#[cfg(test)]
mod user_agent_tests {
    use super::USER_AGENT;

    #[test]
    fn the_user_agent_is_the_brand_s() {
        let version = env!("CARGO_PKG_VERSION");
        let short = k2_core::brand::SHORT_NAME.replace(' ', "");
        assert_eq!(USER_AGENT, format!("{short}/{version} (+{})", k2_core::brand::PUBLIC_SITE));
        if k2_core::brand::BRAND_ID == "k2" {
            assert_eq!(USER_AGENT, format!("K2/{version} (+https://k2.dev)"));
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Extra trust roots for the TLS tests' local CA. Test builds only;
    /// production clients trust the built-in roots and nothing else.
    pub(crate) static TEST_ROOTS: std::cell::RefCell<Vec<reqwest::Certificate>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Test-only name pinning (contract §10.4): answers for a host name in the
/// order given (the last one repeats), each with whether the answer skips
/// the private-range check and the own-address check (a "public" fake on
/// loopback). Every real lookup is counted, so a test can prove none
/// happened. Thread-local: tests call the fetch on their own thread.
#[cfg(test)]
pub(crate) mod test_dns {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::net::{IpAddr, SocketAddr};

    #[derive(Clone)]
    pub(crate) struct Answer {
        pub ips: Vec<IpAddr>,
        pub skip_range: bool,
        pub skip_own: bool,
    }

    thread_local! {
        static PINS: RefCell<HashMap<String, Vec<Answer>>> = RefCell::new(HashMap::new());
        static LOOKUPS: RefCell<usize> = const { RefCell::new(0) };
        static PINNED_LOOKUPS: RefCell<usize> = const { RefCell::new(0) };
    }

    /// Pin `host` to a sequence of answers until the guard drops.
    pub(crate) fn pin(host: &str, answers: Vec<Answer>) -> Guard {
        PINS.with(|p| p.borrow_mut().insert(host.to_string(), answers));
        Guard
    }

    /// A "public" name on loopback: skips both checks.
    pub(crate) fn public(ip: IpAddr) -> Answer {
        Answer { ips: vec![ip], skip_range: true, skip_own: true }
    }

    pub(crate) fn plain(ip: IpAddr) -> Answer {
        Answer { ips: vec![ip], skip_range: false, skip_own: false }
    }

    pub(crate) fn lookup(host: &str, port: u16) -> Option<(Vec<SocketAddr>, bool, bool)> {
        PINS.with(|p| {
            let mut p = p.borrow_mut();
            let answers = p.get_mut(host)?;
            let a = if answers.len() > 1 { answers.remove(0) } else { answers[0].clone() };
            PINNED_LOOKUPS.with(|n| *n.borrow_mut() += 1);
            Some((a.ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect(), a.skip_range, a.skip_own))
        })
    }

    /// The caller's pins, for a helper thread ([`super::bounded_lookup`]).
    pub(crate) fn snapshot() -> HashMap<String, Vec<Answer>> {
        PINS.with(|p| p.borrow().clone())
    }

    /// Install a snapshot on this (helper) thread until the guard drops.
    pub(crate) fn install(pins: HashMap<String, Vec<Answer>>) -> Guard {
        PINS.with(|p| *p.borrow_mut() = pins);
        Guard
    }

    pub(crate) fn count_lookup() {
        LOOKUPS.with(|n| *n.borrow_mut() += 1);
    }

    /// Lookups of any kind (real and pinned) on this thread so far.
    pub(crate) fn lookups() -> usize {
        LOOKUPS.with(|n| *n.borrow()) + PINNED_LOOKUPS.with(|n| *n.borrow())
    }

    pub(crate) struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            PINS.with(|p| p.borrow_mut().clear());
        }
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    //! A local CA, a TLS server, extra trust roots and the air-gap
    //! switch for tests.
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    pub(crate) struct Ca {
        pub cert: rcgen::Certificate,
        pub key: rcgen::KeyPair,
    }

    pub(crate) fn ca() -> Ca {
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).expect("ca params");
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        p.distinguished_name.push(rcgen::DnType::CommonName, "k2 egress test ca");
        p.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign, rcgen::KeyUsagePurpose::CrlSign];
        let key = rcgen::KeyPair::generate().expect("ca key");
        let cert = p.self_signed(&key).expect("ca cert");
        Ca { cert, key }
    }

    pub(crate) fn leaf(ca: &Ca, names: &[&str]) -> (Vec<u8>, Vec<u8>) {
        let mut p = rcgen::CertificateParams::new(names.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .expect("leaf params");
        p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let key = rcgen::KeyPair::generate().expect("leaf key");
        let cert = p.signed_by(&key, &ca.cert, &ca.key).expect("leaf cert");
        (cert.der().to_vec(), key.serialize_der())
    }

    pub(crate) fn root(ca: &Ca) -> reqwest::Certificate {
        reqwest::Certificate::from_der(ca.cert.der()).expect("root der")
    }

    /// Serve `response` over TLS to each connection; returns the port and
    /// a receiver of the raw request heads.
    pub(crate) fn serve(
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
        response: &'static [u8],
    ) -> (u16, std::sync::mpsc::Receiver<Vec<u8>>) {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![rustls::pki_types::CertificateDer::from(cert_der)],
                rustls::pki_types::PrivateKeyDer::Pkcs8(key_der.into()),
            )
            .expect("server cert");
        let cfg = Arc::new(cfg);
        let l = TcpListener::bind("127.0.0.1:0").expect("bind tls");
        let port = l.local_addr().expect("addr").port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(tcp) = s else { return };
                let cfg = cfg.clone();
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let conn = match rustls::ServerConnection::new(cfg) {
                        Ok(c) => c,
                        Err(_) => return,
                    };
                    let mut tls = rustls::StreamOwned::new(conn, tcp);
                    let mut head = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match tls.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    let _ = tx.send(head);
                    let _ = tls.write_all(response);
                    let _ = tls.flush();
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                });
            }
        });
        (port, rx)
    }

    pub(crate) struct Roots;
    impl Roots {
        pub(crate) fn set(c: reqwest::Certificate) -> Roots {
            super::TEST_ROOTS.with(|r| r.borrow_mut().push(c));
            Roots
        }
    }
    impl Drop for Roots {
        fn drop(&mut self) {
            super::TEST_ROOTS.with(|r| r.borrow_mut().clear());
        }
    }

    /// Holds HOME isolation (so the air-gap setting reads a temp file) and
    /// pins `K2_AIRGAP` for the test; restores it on drop.
    pub(crate) struct AirgapEnv {
        // Field order = drop order: restore K2_AIRGAP, then leave HOME.
        _airgap: k2_core::test_env::EnvVar,
        _home: crate::test_support::TempHome,
    }
    impl AirgapEnv {
        pub(crate) fn set(on: bool) -> AirgapEnv {
            let home = crate::test_support::TempHome::new();
            let airgap = k2_core::test_env::EnvVar::set(k2_core::airgap::ENV_VAR, if on { "1" } else { "0" });
            assert_eq!(k2_core::airgap::enabled(), on, "air-gap flag took effect");
            AirgapEnv { _airgap: airgap, _home: home }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::{AirgapEnv, Roots};
    use super::*;
    use std::time::Duration;

    const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    fn u(s: &str) -> url::Url {
        url::Url::parse(s).expect("url")
    }

    #[test]
    fn blocked_literal_needs_an_exact_ip_allowance() {
        let _a = AirgapEnv::set(false);
        let e = Destination::vet(&u("http://127.0.0.1:9/"), false).expect_err("loopback literal");
        assert_eq!(e.code, "address_not_allowed");
        let e = Destination::vet(&u("http://169.254.169.254/latest"), false).expect_err("metadata literal");
        assert_eq!(e.code, "address_not_allowed");
        let d = Destination::vet(&u("http://127.0.0.1:9/"), true).expect("allowlisted literal");
        assert!(d.pinned().is_empty());
    }

    #[test]
    fn names_resolving_to_local_addresses_are_refused() {
        let _a = AirgapEnv::set(false);
        let e = Destination::vet(&u("http://localhost:9/"), true).expect_err("localhost");
        assert_eq!(e.code, "address_not_allowed");
        assert!(!e.hint.contains(":9"), "no port/path in hint: {}", e.hint);
    }

    #[test]
    fn own_interface_addresses_include_loopback() {
        let own = own_addresses();
        assert!(own.contains(&IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)), "{own:?}");
    }

    #[test]
    fn airgap_refuses_names_and_public_literals_before_lookup() {
        let _a = AirgapEnv::set(true);
        for s in ["https://api.stripe.com/v1/charges?key=zzz", "http://localhost:9/", "http://8.8.8.8/"] {
            let e = Destination::vet(&u(s), true).expect_err(s);
            assert_eq!(e.code, "airgap", "{s}");
            assert!(!e.hint.contains("zzz") && !e.hint.contains("/v1"), "{}", e.hint);
        }
        Destination::vet(&u("http://10.0.0.5:8080/x"), true).expect("allowlisted LAN literal");
        assert_eq!(Destination::vet(&u("http://10.0.0.5:8080/x"), false).expect_err("not allowlisted").code, "airgap");
        let pinned = Destination::pinned_for_test("example.test", vec!["127.0.0.1:9".parse().expect("sa")]);
        assert_eq!(client(Purpose::VaultFetch, &pinned, Duration::from_secs(5)).expect_err("name").code, "airgap");
    }

    /// F3: widening `is_blocked_ip` must not loosen air-gap. An exact-IP
    /// site on a 6to4, Teredo, local NAT64, NAT64, documentation or
    /// IPv4-compatible address is still refused under air-gap, even
    /// allowlisted; a real LAN address still passes.
    #[test]
    fn airgap_lan_check_is_narrower_than_the_block_list() {
        let _a = AirgapEnv::set(true);
        for s in [
            "http://[2002:a00:1::]/", "http://[2002:a9fe:a9fe::]/", "http://[2001::1]/", "http://[64:ff9b:1::a00:1]/",
            "http://[64:ff9b::a00:1]/", "http://[2001:db8::1]/", "http://[::a00:1]/", "http://[::ffff:0:a00:1]/",
            "http://192.0.2.1/", "http://224.0.0.1/", "http://255.255.255.255/",
        ] {
            let e = Destination::vet(&u(s), true).expect_err(s);
            assert_eq!(e.code, "airgap", "{s}");
        }
        for s in ["http://10.0.0.5/", "http://[fd00::5]/", "http://127.0.0.1:9/", "http://[::ffff:192.168.1.2]/"] {
            Destination::vet(&u(s), true).unwrap_or_else(|e| panic!("{s}: {e}"));
        }
    }

    /// The bounded lookup: an answer inside the wait is used; a resolver
    /// that hangs gives `timeout` (504) on time while its helper keeps the
    /// hold; a pinned name never reaches the resolver.
    #[test]
    fn bounded_lookup_times_out_and_keeps_the_hold() {
        let _a = AirgapEnv::set(false);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
        let c2 = calls.clone();
        let resolver: Resolver = Arc::new(move |_h: &str, _p: u16| {
            c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = release_rx.lock().expect("rx").recv();
            Err(LookupError::Failed)
        });
        let hold: Arc<dyn Send + Sync> = Arc::new(());
        let weak = Arc::downgrade(&hold);
        let bl = BoundedLookup { resolver: resolver.clone(), wait: Duration::from_millis(300), hold };
        let t = std::time::Instant::now();
        let e = Destination::vet_bounded(&u("http://hang.test/"), &bl, &[]).expect_err("hangs");
        assert_eq!((e.code, e.status), ("timeout", 504));
        assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
        drop(bl);
        assert!(weak.upgrade().is_some(), "the helper still holds it");
        release_tx.send(()).expect("release");
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while weak.upgrade().is_some() {
            assert!(std::time::Instant::now() < until, "the hold was released when the lookup returned");
            std::thread::sleep(Duration::from_millis(10));
        }
        // A pinned public name is answered on this thread: no resolver call.
        let _p = test_dns::pin("pinned.test", vec![test_dns::public("127.0.0.1".parse().expect("ip"))]);
        let before = calls.load(std::sync::atomic::Ordering::SeqCst);
        let bl = BoundedLookup { resolver, wait: Duration::from_millis(300), hold: Arc::new(()) };
        Destination::vet_bounded(&u("http://pinned.test/"), &bl, &[]).expect("pinned");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), before);
        // A refused address (a known public IP) is refused like an own one.
        let e = Destination::vet_bounded(&u("http://pinned.test/"), &bl, &["127.0.0.1".parse().expect("ip")]).expect_err("refused");
        assert_eq!(e.code, "address_not_allowed");
        let e = Destination::vet_bounded(&u("http://93.184.216.34/"), &bl, &["93.184.216.34".parse().expect("ip")]).expect_err("refused literal");
        assert_eq!(e.code, "address_not_allowed");
    }

    /// G2 widening reaches every gate user: `Destination::vet` (vault
    /// fetch, the vault proxy, Garden sources, App fetch, issuer keys,
    /// storage import, mail OAuth, the LLM account check) and
    /// `vet_host_port` (the App egress proxy) refuse the new ranges as
    /// literals and as a name's answers, with the same code as before.
    #[test]
    fn widened_ranges_are_refused_for_every_gate_user() {
        let _a = AirgapEnv::set(false);
        for ip in ["2002:a9fe:a9fe::", "2002:7f00:1::", "2001::1", "64:ff9b:1::a00:1", "100::1", "2001:db8::1", "fec0::1", "::ffff:0:7f00:1", "203.0.113.9"] {
            let lit = if ip.contains(':') { format!("[{ip}]") } else { ip.to_string() };
            let e = Destination::vet(&u(&format!("https://{lit}/x")), false).expect_err(ip);
            assert_eq!((e.code, e.status), ("address_not_allowed", 403), "{ip}");
            let e = vet_host_port(ip, 443).expect_err(ip);
            assert_eq!(e.code, "address_not_allowed", "CONNECT {ip}");
            let _p = test_dns::pin("wide.test", vec![test_dns::plain(ip.parse().expect("ip"))]);
            let e = Destination::vet(&u("https://wide.test/"), false).expect_err(ip);
            assert_eq!(e.code, "address_not_allowed", "name -> {ip}");
            let e = vet_host_port("wide.test", 443).expect_err(ip);
            assert_eq!(e.code, "address_not_allowed", "CONNECT name -> {ip}");
        }
        // A public 6to4 / global address next to the new ranges still passes.
        for ip in ["2002:808:808::1", "2001:4860::8888"] {
            let _p = test_dns::pin("ok.test", vec![test_dns::plain(ip.parse().expect("ip"))]);
            Destination::vet(&u("https://ok.test/"), false).unwrap_or_else(|e| panic!("{ip}: {e}"));
        }
    }

    #[test]
    fn tls_verifies_the_url_host_name_on_a_pinned_address() {
        let _a = AirgapEnv::set(false);
        let ca = test_util::ca();
        let (cert, key) = test_util::leaf(&ca, &["vault-egress.test"]);
        let (port, rx) = test_util::serve(cert, key, OK);
        let _roots = Roots::set(test_util::root(&ca));
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("sa");

        let d = Destination::pinned_for_test("vault-egress.test", vec![addr]);
        let c = client(Purpose::VaultFetch, &d, Duration::from_secs(10)).expect("client");
        let r = c.get(format!("https://vault-egress.test:{port}/x")).send().expect("pinned https");
        assert_eq!(r.status().as_u16(), 200);
        let head = rx.recv_timeout(Duration::from_secs(5)).expect("server saw request");
        let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
        assert!(head.contains(&format!("host: vault-egress.test:{port}")), "{head}");

        // A name the cert doesn't cover fails verification on the same
        // address.
        let d = Destination::pinned_for_test("other-name.test", vec![addr]);
        let c = client(Purpose::VaultFetch, &d, Duration::from_secs(10)).expect("client");
        let e = c.get(format!("https://other-name.test:{port}/")).send().expect_err("wrong name");
        assert!(e.is_connect() || e.is_request(), "tls failure expected");

        // A name that isn't pinned has no resolver to fall back on.
        let d = Destination::pinned_for_test("vault-egress.test", vec![addr]);
        let c = client(Purpose::VaultFetch, &d, Duration::from_secs(10)).expect("client");
        assert!(c.get(format!("https://unpinned.test:{port}/")).send().is_err(), "unpinned name must fail");
    }

    #[test]
    fn tls_refuses_an_untrusted_certificate() {
        let _a = AirgapEnv::set(false);
        let ca = test_util::ca();
        let (cert, key) = test_util::leaf(&ca, &["vault-egress.test"]);
        let (port, _rx) = test_util::serve(cert, key, OK);
        // No extra root: the local CA isn't trusted.
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("sa");
        let d = Destination::pinned_for_test("vault-egress.test", vec![addr]);
        let c = client(Purpose::VaultFetch, &d, Duration::from_secs(10)).expect("client");
        assert!(c.get(format!("https://vault-egress.test:{port}/")).send().is_err(), "untrusted cert must fail");
    }
}
