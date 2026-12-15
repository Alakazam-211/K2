//! The one reader of what a proxy says about a request (0.46.20): the
//! host (`X-Forwarded-Host`), the scheme (`X-Forwarded-Proto`,
//! `Forwarded: proto=`) and the client address (`X-Forwarded-For`).
//!
//! Sign-in cookies, the cookie Origin gate and the login throttle all key
//! off these, so every reader in the dispatcher asks [`Facts`]; none reads
//! the headers itself. The rule (Kessel Steward, go-live MUST, every
//! brand, k2.dev boxes included): a forwarded value that can widen what a
//! request may do (its host, its client address) counts only when someone
//! this daemon trusts put it there. Otherwise the request is answered as
//! what its own connection says: its own `Host` header, its own peer.
//!
//! An https claim (`X-Forwarded-Proto` / `Forwarded: proto=`) counts only
//! when vouched for too (0.47.0, Kessel Steward ruling 4): it decides the
//! cookie's name (`__Host-` or plain), its `Secure`, which cookie name is
//! read and the Origin scheme the cookie gate accepts, so an unsigned one
//! decides nothing. Where nobody vouches, [`Facts::secure`] takes the
//! stricter answer from what the daemon knows itself: every request on the
//! tunnel came through the edge, which serves https only, and a `Host`
//! under one of the box zones is an https name (Steward S3). No redirect
//! or URL the daemon builds reads the scheme claim.
//!
//! Who counts ([`Facts::voucher`]):
//!
//! - **Tunnel listener** ([`Ingress::Tunnel`]): only a request whose K2
//!   edge attestation (`X-K2-Edge-Sig`) verified against this brand's
//!   edge keys. Every tunnel request reaches the daemon from a loopback
//!   splice, so nothing else on it tells a real edge from a visitor who
//!   typed the headers. An unsigned request, or one signed by a kid the
//!   key set doesn't hold, counts as unsigned. The one client address an
//!   attestation vouches for is its signed `ip=`, never an unsigned
//!   `X-Forwarded-For` beside it.
//! - **Loopback** (the main listener, a process on this machine): as
//!   before, a local reverse proxy (Caddy, a BYO BFF) is trusted.
//! - **LAN** (`K2_LISTEN=lan`): a loopback peer re-tagged as a local proxy
//!   (LM4), or a LAN peer listed in `K2_LOGIN_TRUSTED_PROXIES`. Any other
//!   LAN peer is the client itself and its forwarded headers are ignored.
//! - **App link**: never.
//!
//! The connection's own scheme is `https` when this daemon ended the TLS
//! itself (the E2E splice, [`TlsOrigin::Daemon`]); every other listener is
//! plain HTTP, and an https claim (above) can add `Secure`.
//!
//! Other readers stay on the raw headers on purpose, because there too they
//! can only make the daemon stricter, never looser: the hosted web markers
//! a phone-credential route refuses ([`marks_web_app_host`]) and the LM4
//! rule that a loopback caller naming a proxy hop is not "local"
//! ([`names_a_proxy_hop`]). A header a visitor adds there only gets their
//! own request refused.

use std::net::IpAddr;

use super::dispatcher::{Ingress, TlsOrigin};

/// Who vouches for the forwarded headers on one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Voucher {
    /// A K2 edge attestation that verified on the tunnel listener, with
    /// its signed client address (`None` when the edge sent `ip=-` or an
    /// address that doesn't parse).
    Edge { ip: Option<IpAddr> },
    /// A local reverse proxy, or a LAN proxy the operator listed.
    Proxy,
    /// Nobody: the forwarded headers are ignored.
    Nobody,
}

/// What the daemon knows about one request's connection, from its own
/// listeners only. Build with [`Facts::new`]; add a verified attestation
/// with [`Facts::attested`] / [`Facts::edge_ip`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Facts<'a> {
    ingress: Ingress,
    peer: Option<IpAddr>,
    /// The `ip=` of this request's edge attestation, set only after the
    /// attestation verified (`"-"` for an attestation with no address).
    edge_ip: Option<&'a str>,
    trusted: &'a [IpAddr],
}

impl<'a> Facts<'a> {
    /// A request on `ingress` from socket peer `peer`; `trusted` is
    /// `K2_LOGIN_TRUSTED_PROXIES`. Unsigned until [`Self::attested`].
    pub(crate) fn new(ingress: Ingress, peer: Option<IpAddr>, trusted: &'a [IpAddr]) -> Self {
        Facts { ingress, peer, edge_ip: None, trusted }
    }

    /// The same request, carrying `att` when its edge attestation verified
    /// (`None`: unsigned, or the signature didn't verify). The dispatcher
    /// hands over only the signed `ip=` ([`Self::edge_ip`]).
    #[cfg(test)]
    pub(crate) fn attested(self, att: Option<&'a k2_core::edge_attest::Attestation>) -> Self {
        self.edge_ip(att.map(|a| a.ip.as_str()))
    }

    /// [`Self::attested`] from the verified attestation's `ip=` alone.
    pub(crate) fn edge_ip(self, ip: Option<&'a str>) -> Self {
        Facts { edge_ip: ip, ..self }
    }

    /// Who vouches for this request's forwarded headers (module doc).
    pub(crate) fn voucher(&self) -> Voucher {
        match self.ingress {
            Ingress::Tunnel { .. } => match self.edge_ip {
                Some(ip) => Voucher::Edge { ip: parse_hop_ip(ip) },
                None => Voucher::Nobody,
            },
            Ingress::Loopback if self.peer.is_some_and(|p| p.is_loopback()) => Voucher::Proxy,
            Ingress::Lan if self.peer.is_some_and(|p| p.is_loopback() || self.trusted.contains(&p)) => {
                Voucher::Proxy
            }
            Ingress::Loopback | Ingress::Lan | Ingress::App => Voucher::Nobody,
        }
    }

    fn vouched(&self) -> bool {
        self.voucher() != Voucher::Nobody
    }

    /// True when this daemon ended the visitor's TLS itself.
    pub(crate) fn own_tls(&self) -> bool {
        self.ingress == Ingress::Tunnel { tls: TlsOrigin::Daemon }
    }

    /// Whether to treat the request as https (module doc): the connection's
    /// own TLS, any request on the tunnel (the edge serves https only), a
    /// `Host` under one of the box zones, or an https claim from a hop this
    /// daemon vouches for. Drives the session cookie's name and `Secure`,
    /// which name is read, and the cookie gate's Origin scheme. An unsigned
    /// claim decides none of them; without one, the stricter answer.
    pub(crate) fn secure(&self, headers_blob: &str) -> bool {
        self.own_tls()
            || matches!(self.ingress, Ingress::Tunnel { .. })
            || host_under_box_zone(headers_blob)
            || (self.vouched() && claims_https(headers_blob))
    }

    /// The first `X-Forwarded-Host` value (lowercase), only when vouched
    /// for. `None`: the request's own `Host` is the host it asked for.
    pub(crate) fn forwarded_host(&self, headers_blob: &str) -> Option<String> {
        if !self.vouched() {
            return None;
        }
        first_forwarded_host(headers_blob)
    }

    /// The client address a vouched-for hop names: an edge's signed `ip=`,
    /// or a trusted proxy's right-most `X-Forwarded-For` hop (never a
    /// loopback one: that proxy doesn't know the client either). `None`
    /// when nobody vouches; callers fall back to the relay's address or
    /// the socket peer.
    pub(crate) fn client_ip(&self, headers_blob: &str) -> Option<IpAddr> {
        match self.voucher() {
            Voucher::Edge { ip } => ip,
            Voucher::Proxy => rightmost_forwarded_ip(headers_blob).filter(|ip| !ip.is_loopback()),
            Voucher::Nobody => None,
        }
    }
}

/// The request line and headers only (a peeked buffer may hold body bytes,
/// and a body line must never pass for a header).
fn head(headers_blob: &str) -> &str {
    super::http::request_head(headers_blob)
}

/// Whether the headers CLAIM https (`X-Forwarded-Proto: https`, leftmost
/// value, or `Forwarded: proto=https`). Read it through [`Facts::secure`].
pub(crate) fn claims_https(headers_blob: &str) -> bool {
    for line in head(headers_blob).lines() {
        let Some(colon) = line.find(':') else { continue };
        let (name, rest) = line.split_at(colon);
        let value = rest[1..].trim();
        if name.trim().eq_ignore_ascii_case("x-forwarded-proto") {
            let first = value.split(',').next().unwrap_or(value).trim();
            if first.eq_ignore_ascii_case("https") {
                return true;
            }
        }
        if name.trim().eq_ignore_ascii_case("forwarded") {
            // RFC 7239: Forwarded: for=…;proto=https;…
            for directive in value.split(';') {
                if let Some(proto) = directive.trim().strip_prefix("proto=") {
                    if proto.trim().trim_matches('"').eq_ignore_ascii_case("https") {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Whether the request's own `Host` (port dropped, any case, a trailing
/// dot ignored) is a box zone or a name under one: an https-only name.
fn host_under_box_zone(headers_blob: &str) -> bool {
    let Some(h) = super::http::extract_host(head(headers_blob)) else { return false };
    let h = super::http::host_no_port(h.trim()).trim_end_matches('.').to_ascii_lowercase();
    !h.is_empty() && k2_core::hosts::BOX_NAME_ZONES.iter().any(|z| h == *z || h.ends_with(&format!(".{z}")))
}

/// The first `X-Forwarded-Host` value, lowercase, first entry of a list.
fn first_forwarded_host(headers_blob: &str) -> Option<String> {
    let h = super::http::extract_header(head(headers_blob), "x-forwarded-host")?;
    let first = h.split(',').next().unwrap_or("").trim().to_ascii_lowercase();
    (!first.is_empty()).then_some(first)
}

/// Whether an `X-Forwarded-Host` under the hosted web zone is present,
/// vouched for or not. For refusals only (a phone credential must never
/// come through the edge), never to admit anything.
pub(crate) fn marks_web_app_host(headers_blob: &str) -> bool {
    super::http::extract_header(headers_blob, "x-forwarded-host")
        .is_some_and(|h| k2_core::hosts::mentions_web_app_zone(&super::http::host_no_port(h).to_ascii_lowercase()))
}

/// LM4: whether header `name` (lowercase) names a proxy hop, so a loopback
/// caller carrying it is a local reverse proxy relaying someone else (it
/// only ever makes the request less trusted).
pub(crate) fn names_a_proxy_hop(name: &str) -> bool {
    matches!(name, "x-forwarded-for" | "forwarded" | "x-real-ip") || name.starts_with("tailscale-user-")
}

/// Parse one forwarded hop: a bare IP, `v4:port`, `[v6]` or `[v6]:port`,
/// optionally quoted. IPv4-mapped IPv6 collapses to IPv4. Garbage → `None`.
pub(crate) fn parse_hop_ip(hop: &str) -> Option<IpAddr> {
    let s = hop.trim().trim_matches('"');
    if s.is_empty() {
        return None;
    }
    let ip = s
        .parse::<IpAddr>()
        .ok()
        .or_else(|| s.parse::<std::net::SocketAddr>().ok().map(|a| a.ip()))
        .or_else(|| {
            s.strip_prefix('[')
                .and_then(|r| r.strip_suffix(']'))
                .and_then(|r| r.parse::<IpAddr>().ok())
        })?;
    Some(ip.to_canonical())
}

/// The right-most `X-Forwarded-For` hop (last header line, last entry):
/// the hop the nearest proxy appended. Never `CF-Connecting-IP`. A raw
/// read; [`Facts::client_ip`] decides whether it counts.
pub(crate) fn rightmost_forwarded_ip(headers_blob: &str) -> Option<IpAddr> {
    let mut last: Option<&str> = None;
    for line in head(headers_blob).lines() {
        let Some(colon) = line.find(':') else { continue };
        let (name, rest) = line.split_at(colon);
        if name.trim().eq_ignore_ascii_case("x-forwarded-for") {
            let v = rest[1..].trim();
            if !v.is_empty() {
                last = Some(v);
            }
        }
    }
    parse_hop_ip(last?.rsplit(',').next()?)
}
