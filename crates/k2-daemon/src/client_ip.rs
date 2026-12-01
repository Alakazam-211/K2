//! The real client address for tunnelled Apps (0.46.3; Rosson 2026-10-20).
//!
//! Before this, K2 Connect reached the box as raw bytes: HAProxy passthrough
//! → frps → frpc → the E2E listener, which terminates TLS and splices to the
//! App. Every App saw peer 127.0.0.1 and got the client's own
//! `X-Forwarded-For` unchanged, so a per-IP limit or lockout in an App was
//! bypassable.
//!
//! Now:
//!
//! 1. **Edge.** HAProxy sends PROXY v2 to frps (patched to read it, from
//!    loopback only), so frps knows the client. frpc's
//!    `transport.proxyProtocolVersion = "v2"` puts one PROXY v2 header in
//!    front of each connection it forwards to the E2E listener.
//! 2. **Box, trust.** Only the E2E listener reads that header (it is frpc's
//!    `localPort`, bound on loopback): [`read_tunnel_preamble`]. A header
//!    from a non-loopback peer is never read. No other listener (main HTTP,
//!    tunnel ingress, App front ports, the :443 front) ever parses one. A
//!    stream that starts with a TLS record has no header (frpc on an old
//!    config): no client IP. A loopback / unspecified source (an old relay,
//!    where frps only saw HAProxy) is no client IP either. The relay only
//!    passes streams that start with a TLS ClientHello, so the first bytes
//!    can't be a client-written header.
//! 3. **Box, Apps.** Where the E2E listener splices to an App (unless its
//!    manifest says `host.clientIp: false`; a `--cmd` App starts raw), or to
//!    a nested service that opted in (`k2 publish client-ip <label> on`;
//!    nested services stay a raw splice by default, any protocol),
//!    [`forward`] runs every HTTP/1.1 request on the connection
//!    through a rewrite: every client copy of the headers K2 owns
//!    ([`OWNED`]: `X-K2-Client-IP`, `X-Forwarded-For`, `X-Real-IP`,
//!    `Forwarded`, …; `_` spellings too) is dropped, and when K2 knows the
//!    client it adds exactly one `X-K2-Client-IP`, `X-Forwarded-For` and
//!    `X-Real-IP` with that address. No client IP → none of them, never a
//!    client's. Keep-alive, pipelining, chunked bodies, `Expect:
//!    100-continue` and WebSocket upgrades work; after a `101` the
//!    connection is raw both ways. HTTP/2 can't arrive: the listener's ALPN
//!    offers only `http/1.1`, and anything that isn't HTTP/1.x (the h2
//!    preface included) is answered `400` and closed rather than passed
//!    through unrewritten.
//! 4. **Box, K2 itself.** The splice to the tunnel-ingress dispatcher is a
//!    loopback hop; the splicer records `hop local address → client IP`
//!    ([`register_hop`]) and the dispatcher reads it back by its peer
//!    address ([`hop_client_ip`]) for the login throttle and the auth
//!    audit. Only this process writes the table, so nothing a client sends
//!    can put an address in it.
//!
//! An App's local front port (`apps::router`) gets the same rewrite in
//! [`Mode::Local`]: K2's own hop keeps its address, and a hop whose visitor
//! K2 doesn't know loses every client copy; any other local caller only loses
//! `X-K2-Client-IP` (a local reverse proxy's `X-Forwarded-For` is its own
//! business, as today).
//!
//! **When the App gets no address.** K2 sets `X-K2-Client-IP` only for a
//! visitor it knows: front443's PROXY header (the box's own :443), or
//! frpc's once K2 Connect's relay passes the visitor's address (`k2 tunnel
//! status`: "Visitor IPs"). Until the relay does, every tunnel connection
//! (the k2.dev label, a custom name through the relay) reaches the App with
//! none, and K2's own per-visitor limits wait too; the per-App ones hold.
//!
//! **K2's own answers on an App's host** (App phone pairing, 0.46.5):
//! [`forward_with`] takes a [`LocalAnswer`]. A `GET`/`HEAD` with no body
//! that it answers (the pairing link files, `app_pairing::links`) never
//! reaches the App: K2's answer is written in order, after every earlier
//! response on the connection, then the connection closes
//! (`Connection: close`), at any position on a keep-alive connection.
//! [`peek_head`] reads a connection's first request head before the App
//! is dialed, so the files are served while the App is down.
//!
//! **K2's gate on a published site** (`k2 publish` visibility, 0.46.7):
//! [`forward_gated`] takes [`GateHooks`]. Unlike the two hooks above, the
//! gate sees every request on the connection (any method, keep-alive,
//! pipelined, upgrades) with K2's own cookies, and K2's cookies are taken
//! out of what the site receives. [`peek_gate_request`] gives `site_gate`
//! the first request before anything is dialed, so a visitor who fails
//! never causes a connection to the site.
//!
//! **K2's other doors on an App's host** (0.46.10): [`forward_diverted`]
//! takes a [`Divert`], asked about every request with its head exactly as
//! the client sent it (the call door, the transfer door and the native
//! signal lane, `apps::voice_door`). A request it claims never moves: the
//! responses before it are written in order, the forwarder stops, and every
//! byte of that request and after it is handed back for K2 to serve, as if
//! it were the first request of a fresh connection. Before this, those doors
//! read only a connection's first request, and a door request later on a
//! keep-alive connection reached the App.
//!
//! **The per-request log** (`k2 app requests`): given a [`RequestSink`],
//! [`forward_diverted`] hands it one [`RequestRecord`] per request on the
//! connection (and two per WebSocket: the upgrade and the close), K2's own
//! answers included, once both the request and its response are done (or
//! the connection ended). The record carries the path without its query
//! (`k2_core::app_requests::safe_path`), the status, the bytes each way and
//! the timings, never a header value or a body. The sink only queues
//! (`apps::requests`): nothing here waits on a write.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{watch, Notify};

use crate::front443::proxy_v2;
use k2_core::product_name;

/// The one header Apps should trust for the client address.
pub const HEADER: &str = "X-K2-Client-IP";

/// Request headers K2 owns on the way into an App (lowercase, `-` form).
/// Every client copy is dropped; K2 sets the first three itself.
pub const OWNED: &[&str] = &[
    "x-k2-client-ip",
    "x-forwarded-for",
    "x-real-ip",
    "forwarded",
    "x-client-ip",
    "true-client-ip",
    "cf-connecting-ip",
    "x-cluster-client-ip",
    "fastly-client-ip",
    "x-original-forwarded-for",
];

/// What a client may say about the scheme, host and path it used, which
/// K2 also owns where it ended the TLS itself ([`Rule::Https`]: the App TLS
/// door, a `--skin` site's helper behind the tunnel). Every client copy is
/// dropped; K2 sets `X-Forwarded-Proto: https` (0.46.20: also the host,
/// SSL, port and prefix claims).
const DOOR_OWNED: &[&str] = &["x-forwarded-proto", "x-forwarded-host", "x-forwarded-ssl", "x-forwarded-port", "x-forwarded-prefix"];

/// Longest request / response head we buffer: 128 KiB (0.46.7, the same
/// as Sew's engine, so an App on the door takes any head Sew takes; it was
/// 64 KiB). Longer is a 431.
const MAX_HEAD: usize = 128 * 1024;
/// Most header lines in a request (more is a 431).
const MAX_REQ_HEADERS: usize = 128;
/// Most header lines in a response we can still frame.
const MAX_RESP_HEADERS: usize = 256;
/// Longest chunk-size or trailer line.
const MAX_LINE: usize = 8 * 1024;

/// A header name as frameworks compare it: lowercase, `_` read as `-`
/// (CGI-style stacks fold `X_Forwarded_For` into `X-Forwarded-For`).
fn normalized(name: &str) -> String {
    name.bytes().map(|b| if b == b'_' { '-' } else { b.to_ascii_lowercase() as char }).collect()
}

fn is_owned(norm: &str) -> bool {
    OWNED.contains(&norm)
}

// ── PROXY v2 on the E2E listener ──────────────────────────────────────

/// The client address a parsed header vouches for. Loopback and
/// unspecified sources are no client: an old relay's frps only saw HAProxy
/// on 127.0.0.1. 0.46.8 (PB-6, vs-live PB-A6): neither is one of K2's own
/// relays (`relay_addrs`): a relay that passed its own address would put
/// every visitor in one bucket. Counted as `relayAsClient`.
pub fn trusted_source(p: &proxy_v2::Parsed) -> Option<IpAddr> {
    match p {
        proxy_v2::Parsed::Tcp { src, .. } => {
            let ip = proxy_v2::canonical(src.ip());
            if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
                return None;
            }
            if crate::relay_addrs::is_relay(&ip) {
                crate::relay_addrs::note_relay_as_client();
                return None;
            }
            Some(ip)
        }
        proxy_v2::Parsed::Local | proxy_v2::Parsed::Other => None,
    }
}

/// The [`read_tunnel_preamble`] error for a loopback peer that connected
/// and closed without sending a byte.
pub const CLOSED_BEFORE_FIRST_BYTE: &str = "closed before the first byte";

/// Read frpc's PROXY v2 header off a connection the E2E listener accepted,
/// before the TLS handshake, by `deadline`.
///
/// - `peer` not loopback → nothing is read, `Ok(None)` (frpc is local).
/// - The first byte isn't the v2 signature's (a TLS record: frpc on an
///   older config) → nothing is read, `Ok(None)`.
/// - A header → it is consumed; `Ok(Some(ip))` when it names a real
///   client ([`trusted_source`]), else `Ok(None)`.
/// - A malformed or truncated header, a close or the deadline → `Err`;
///   the caller drops the connection. A close before any byte is exactly
///   [`CLOSED_BEFORE_FIRST_BYTE`] (a loopback liveness probe, see
///   `tunnel_tls_listener::serve_one`).
pub async fn read_tunnel_preamble(
    tcp: &mut TcpStream,
    peer: SocketAddr,
    deadline: tokio::time::Instant,
) -> Result<Option<IpAddr>, String> {
    if !proxy_v2::canonical(peer.ip()).is_loopback() {
        return Ok(None);
    }
    let read = async {
        let mut first = [0u8; 1];
        let n = tcp.peek(&mut first).await.map_err(|e| format!("read before TLS: {e}"))?;
        if n == 0 {
            return Err(CLOSED_BEFORE_FIRST_BYTE.to_string());
        }
        if first[0] != proxy_v2::SIGNATURE[0] {
            return Ok(None);
        }
        let mut header = vec![0u8; proxy_v2::FIXED_LEN];
        tcp.read_exact(&mut header).await.map_err(|e| format!("PROXY v2 header: {e}"))?;
        let len = proxy_v2::block_len(&header).map_err(|e| e.to_string())?;
        header.resize(proxy_v2::FIXED_LEN + len, 0);
        tcp.read_exact(&mut header[proxy_v2::FIXED_LEN..])
            .await
            .map_err(|e| format!("PROXY v2 address block: {e}"))?;
        let (parsed, _) = proxy_v2::parse(&header).map_err(|e| e.to_string())?;
        Ok(trusted_source(&parsed))
    };
    match tokio::time::timeout_at(deadline, read).await {
        Ok(r) => r,
        Err(_) => Err("timed out before the TLS handshake (slowloris/half-open) — dropped".to_string()),
    }
}

// ── K2's own loopback hops ────────────────────────────────────────────

/// K2's own loopback hops: the hop's local address → the visitor it
/// carries (`None`: a hop from the internet whose visitor K2 doesn't know,
/// such as a tunnel connection before the relay passes addresses).
fn hops() -> &'static Mutex<HashMap<SocketAddr, Option<IpAddr>>> {
    static H: OnceLock<Mutex<HashMap<SocketAddr, Option<IpAddr>>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(HashMap::new()))
}

fn canonical_addr(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(proxy_v2::canonical(a.ip()), a.port())
}

/// While alive, the hop's local address maps to the client IP.
#[must_use = "the hop is forgotten when this guard drops"]
pub struct Hop(Option<SocketAddr>);

impl Drop for Hop {
    fn drop(&mut self) {
        if let Some(a) = self.0 {
            hops().lock().unwrap_or_else(|p| p.into_inner()).remove(&a);
        }
    }
}

/// Record that `upstream` (a loopback connection this daemon opened for a
/// tunnelled client) carries `ip`. Register before writing to it: the
/// other end looks it up once request bytes arrive. A hop is recorded with
/// no visitor too (0.46.12): an App's front port then still treats it as
/// internet traffic and drops every client copy of the forwarding headers.
pub fn register_hop(upstream: &TcpStream, ip: Option<IpAddr>) -> Hop {
    match upstream.local_addr() {
        Ok(local) => {
            let local = canonical_addr(local);
            hops().lock().unwrap_or_else(|p| p.into_inner()).insert(local, ip);
            Hop(Some(local))
        }
        Err(_) => Hop(None),
    }
}

/// `Some(visitor)` when `peer` is one of K2's own hops (the visitor itself
/// may be unknown), `None` for any other caller.
fn hop_of(peer: SocketAddr) -> Option<Option<IpAddr>> {
    hops().lock().unwrap_or_else(|p| p.into_inner()).get(&canonical_addr(peer)).copied()
}

/// The client behind a loopback peer, when the peer is one of K2's own
/// hops from the tunnel and K2 knows that client.
pub fn hop_client_ip(peer: SocketAddr) -> Option<IpAddr> {
    hop_of(peer).flatten()
}

// ── The HTTP/1.1 rewrite ──────────────────────────────────────────────

/// Where the bytes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Through the K2 Connect tunnel: drop every client copy of [`OWNED`];
    /// `Some(ip)` adds K2's own headers.
    Tunnel(Option<IpAddr>),
    /// An App's loopback front port. K2's own hop (found by `peer`) is
    /// treated as `Tunnel(<the visitor it carries, if known>)`; anyone else
    /// only loses `X-K2-Client-IP`.
    Local { peer: Option<SocketAddr> },
    /// The App TLS door (0.46.6, custom App names): as `Tunnel`, and K2
    /// also owns `X-Forwarded-Proto`: every request carries exactly
    /// `X-Forwarded-Proto: https` (TLS ended at the door), so an App marks
    /// its session cookie Secure. `Host` passes through unchanged. Also a
    /// `--skin` site's browser helper behind a nested label (0.46.20,
    /// `tunnel_tls_listener::nested_rewrite`): TLS ended at the tunnel.
    Door(Option<IpAddr>),
}

/// What the rewrite does, resolved once per connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// Drop every [`OWNED`] header; add K2's when `Some`.
    Set(Option<IpAddr>),
    /// [`Rule::Set`] plus [`DOOR_OWNED`]: dropped from the client,
    /// `X-Forwarded-Proto: https` added by K2 (the App TLS door, a skin
    /// helper behind the tunnel).
    Https(Option<IpAddr>),
    /// Drop `X-K2-Client-IP` only.
    StripK2,
}

impl Rule {
    fn drops(self, norm: &str) -> bool {
        match self {
            Rule::Set(_) => is_owned(norm),
            Rule::Https(_) => is_owned(norm) || DOOR_OWNED.contains(&norm),
            Rule::StripK2 => norm == "x-k2-client-ip",
        }
    }

    /// The visitor K2 vouches for on this connection, if any.
    fn visitor(self) -> Option<IpAddr> {
        match self {
            Rule::Set(ip) | Rule::Https(ip) => ip,
            Rule::StripK2 => None,
        }
    }
}

fn resolve(mode: Mode) -> Rule {
    match mode {
        Mode::Tunnel(ip) => Rule::Set(ip),
        Mode::Door(ip) => Rule::Https(ip),
        // K2's own hop is internet traffic, visitor known or not: every
        // client copy goes. Anyone else on the box only loses K2's header.
        Mode::Local { peer } => match peer.and_then(hop_of) {
            Some(ip) => Rule::Set(ip),
            None => Rule::StripK2,
        },
    }
}

/// The client address K2 vouches for on a connection in `mode`, if any:
/// the one the rewrite would put in `X-Forwarded-For` (a local caller that
/// isn't K2's own hop has none).
pub fn visitor_of(mode: Mode) -> Option<IpAddr> {
    resolve(mode).visitor()
}

/// A read half with its own buffer.
struct Reader<R> {
    r: R,
    buf: Vec<u8>,
    pos: usize,
    /// Counts every byte consumed (and everything [`Reader::copy_rest`]
    /// moves) while set: the current request's bytes for its log row.
    meter: Option<Arc<AtomicU64>>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    fn new(r: R) -> Self {
        Self { r, buf: Vec::new(), pos: 0, meter: None }
    }

    fn data(&self) -> &[u8] {
        &self.buf[self.pos..]
    }

    fn consume(&mut self, n: usize) {
        if let Some(m) = &self.meter {
            m.fetch_add(n as u64, Ordering::Relaxed);
        }
        self.pos += n;
        if self.pos >= self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
    }

    /// Read more; `Ok(0)` at EOF. Cancel-safe (nothing is lost if the
    /// future is dropped before it completes).
    async fn fill(&mut self) -> io::Result<usize> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut tmp = [0u8; 16 * 1024];
        let n = self.r.read(&mut tmp).await?;
        self.buf.extend_from_slice(&tmp[..n]);
        Ok(n)
    }

    async fn copy_exact<W: AsyncWrite + Unpin>(&mut self, mut n: u64, w: &mut W) -> io::Result<()> {
        while n > 0 {
            if self.data().is_empty() && self.fill().await? == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "body ended early"));
            }
            let take = (self.data().len() as u64).min(n) as usize;
            w.write_all(&self.data()[..take]).await?;
            self.consume(take);
            n -= take as u64;
        }
        Ok(())
    }

    /// Everything buffered, then the rest of the stream.
    async fn copy_rest<W: AsyncWrite + Unpin>(&mut self, w: &mut W) -> io::Result<()> {
        if !self.data().is_empty() {
            w.write_all(self.data()).await?;
            let n = self.data().len();
            self.consume(n);
        }
        match self.meter.clone() {
            Some(m) => {
                tokio::io::copy(&mut self.r, &mut Counting { w, n: &m }).await?;
            }
            None => {
                tokio::io::copy(&mut self.r, w).await?;
            }
        }
        Ok(())
    }

    /// One CRLF-terminated line, without the CRLF. A bare LF, a stray CR
    /// or more than `MAX_LINE` bytes is an error. Returns the line and the
    /// raw bytes it took (for forwarding verbatim).
    async fn line(&mut self) -> io::Result<(Vec<u8>, Vec<u8>)> {
        loop {
            if let Some(i) = self.data().iter().position(|&b| b == b'\n') {
                let raw = self.data()[..=i].to_vec();
                self.consume(i + 1);
                let Some(body) = raw.strip_suffix(b"\r\n") else {
                    return Err(bad("line ends in a bare LF"));
                };
                if body.contains(&b'\r') {
                    return Err(bad("stray CR in a line"));
                }
                return Ok((body.to_vec(), raw));
            }
            if self.data().len() > MAX_LINE {
                return Err(bad("line too long"));
            }
            if self.fill().await? == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stream ended mid-line"));
            }
        }
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// A strict chunk-size: hex digits, then optional `;extensions` (BWS
/// allowed before `;`).
fn chunk_size(line: &[u8]) -> io::Result<u64> {
    let size_part = match line.iter().position(|&b| b == b';') {
        Some(i) => line[..i].trim_ascii_end(),
        None => line,
    };
    if size_part.is_empty() || size_part.len() > 15 || !size_part.iter().all(u8::is_ascii_hexdigit) {
        return Err(bad("bad chunk size"));
    }
    u64::from_str_radix(std::str::from_utf8(size_part).map_err(|_| bad("bad chunk size"))?, 16)
        .map_err(|_| bad("bad chunk size"))
}

/// A trailer / header line's name, when it is a valid token followed
/// directly by `:`.
fn field_name(line: &[u8]) -> Option<&str> {
    let i = line.iter().position(|&b| b == b':')?;
    let name = &line[..i];
    let tchar = |b: &u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b);
    (!name.is_empty() && name.iter().all(tchar)).then(|| std::str::from_utf8(name).ok()).flatten()
}

/// Copy a chunked body. `rule` set: re-serialize the framing canonically
/// and drop owned trailers (requests: the App sees exactly the framing we
/// read). `None`: forward the bytes verbatim (responses).
async fn copy_chunked<R, W>(rd: &mut Reader<R>, w: &mut W, rule: Option<Rule>) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    loop {
        let (line, raw) = rd.line().await?;
        let size = chunk_size(&line)?;
        match rule {
            Some(_) => w.write_all(format!("{size:x}\r\n").as_bytes()).await?,
            None => w.write_all(&raw).await?,
        }
        if size == 0 {
            loop {
                let (t, raw) = rd.line().await?;
                if t.is_empty() {
                    w.write_all(b"\r\n").await?;
                    return Ok(());
                }
                let name = field_name(&t).ok_or_else(|| bad("bad trailer line"))?;
                match rule {
                    Some(rule) if rule.drops(&normalized(name)) => {}
                    Some(_) => {
                        w.write_all(&t).await?;
                        w.write_all(b"\r\n").await?;
                    }
                    None => w.write_all(&raw).await?,
                }
            }
        }
        rd.copy_exact(size, w).await?;
        let (end, _) = rd.line().await?;
        if !end.is_empty() {
            return Err(bad("chunk data longer than its size"));
        }
        w.write_all(b"\r\n").await?;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    None,
    Length(u64),
    Chunked,
}

/// One rewritten request head.
#[derive(Debug)]
struct RequestHead {
    bytes: Vec<u8>,
    body: Body,
    is_head: bool,
    upgrade: bool,
    method: String,
    path: String,
    /// The request's `Host` (the last one when sent twice).
    host: Option<String>,
    /// The cookies [`rewrite_request`] was asked to take out, as `(name,
    /// value)`. They are not in `bytes`.
    taken_cookies: Vec<(String, String)>,
    origin: Option<String>,
    accept: Option<String>,
    sec_fetch_dest: Option<String>,
    /// `Content-Type` and `User-Agent`, for the sign-in door ([`DoorHook`]).
    content_type: Option<String>,
    user_agent: Option<String>,
    /// The head exactly as the client sent it, kept only for a [`Divert`]
    /// (empty otherwise).
    raw: Vec<u8>,
    /// How many bytes the head took on the wire (as sent).
    head_len: usize,
}

/// One request, as K2's gate sees it ([`GateHooks`]).
#[derive(Debug, Clone)]
pub struct GateRequest {
    pub method: String,
    /// The path and query, as sent.
    pub path: String,
    pub host: Option<String>,
    /// K2's own cookies on this request (`GateHooks::strip_cookies`).
    pub cookies: Vec<(String, String)>,
    pub origin: Option<String>,
    /// A top-level page view: `Sec-Fetch-Dest: document`, or for a client
    /// that doesn't send it, `Accept` naming `text/html`.
    pub is_document: bool,
    /// Not a page view, and `Accept` names `application/json`: K2's own
    /// refusals answer in JSON.
    pub wants_json: bool,
    /// An upgrade (a WebSocket): it never comes back to HTTP if allowed.
    pub upgrade: bool,
    /// `Some(n)` = a `Content-Length` body.
    pub content_length: Option<u64>,
    pub chunked: bool,
    /// The address K2 vouches for (PROXY v2), never a header's.
    pub client_ip: Option<IpAddr>,
}

impl RequestHead {
    fn gate_request(&self, client_ip: Option<IpAddr>) -> GateRequest {
        let is_document = match self.sec_fetch_dest.as_deref() {
            Some(d) => d.trim().eq_ignore_ascii_case("document"),
            None => self.accept.as_deref().is_some_and(|a| a.to_ascii_lowercase().contains("text/html")),
        };
        let wants_json =
            !is_document && self.accept.as_deref().is_some_and(|a| a.to_ascii_lowercase().contains("application/json"));
        GateRequest {
            method: self.method.clone(),
            path: self.path.clone(),
            host: self.host.clone(),
            cookies: self.taken_cookies.clone(),
            origin: self.origin.clone(),
            is_document,
            wants_json,
            upgrade: self.upgrade,
            content_length: match self.body {
                Body::Length(n) => Some(n),
                _ => None,
            },
            chunked: self.body == Body::Chunked,
            client_ip,
        }
    }
}

/// What K2's gate says about one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateVerdict {
    /// Forward it (without K2's cookies).
    Allow,
    /// K2's whole answer, ending the connection (`Connection: close`). The
    /// site never sees the request.
    Answer(Vec<u8>),
}

/// The gate's check. It may reach the database, so it is async.
pub type AccessGate = std::sync::Arc<
    dyn Fn(GateRequest) -> std::pin::Pin<Box<dyn std::future::Future<Output = GateVerdict> + Send>> + Send + Sync,
>;

/// [`forward_gated`]'s hooks.
pub struct GateHooks {
    pub gate: AccessGate,
    /// Cookies (exact names, any case) K2 keeps from the site.
    pub strip_cookies: &'static [&'static str],
    /// Complete `\r\n` header lines added to every response, a `101`
    /// included (dev mode's `X-K2-Mode`). Empty for none.
    pub response_lines: Vec<u8>,
}

/// K2's own answer to a request on an App's connection: `(method,
/// path and query, Host)` → the whole response (it must end the
/// connection: `Connection: close`), or `None` for the App to answer.
pub type LocalAnswer = std::sync::Arc<dyn Fn(&str, &str, Option<&str>) -> Option<Vec<u8>> + Send + Sync>;

/// The body of a request on the sign-in door, as K2 read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoorBody {
    /// The whole `Content-Length` body (empty when there was none).
    Bytes(Vec<u8>),
    /// `Content-Length` over [`DoorHook::max_body`]: nothing was read.
    TooLarge,
    /// A chunked body: refused (the door takes `Content-Length` only).
    LengthRequired,
    /// The body didn't arrive by [`DoorHook::body_deadline`].
    Timeout,
    /// The client closed mid-body.
    Cut,
    /// An upgrade (a WebSocket) on the door: refused.
    Upgrade,
}

/// One request on K2's sign-in door (`apps::auth_door`): never a byte of
/// it reaches the App.
#[derive(Debug, Clone)]
pub struct DoorCall {
    pub method: String,
    /// The path and query, as sent.
    pub path: String,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub content_type: Option<String>,
    pub user_agent: Option<String>,
    /// The address K2 vouches for (PROXY v2), never a header's.
    pub visitor: Option<IpAddr>,
    pub body: DoorBody,
}

/// The door's answer to one [`DoorCall`]: the whole response, which must
/// end the connection (`Connection: close`).
pub type DoorAnswer =
    std::sync::Arc<dyn Fn(DoorCall) -> std::pin::Pin<Box<dyn std::future::Future<Output = Vec<u8>> + Send>> + Send + Sync>;

/// The sign-in door on an App's rewrite path (0.46.9,
/// prd-app-hosted-sign-in-v1 vs-live V1): checked on **every** request of
/// the connection, ahead of the gate, G2 and the local answers, so a door
/// request never reaches the App, first or mid keep-alive.
#[derive(Clone)]
pub struct DoorHook {
    /// Is this request target the door's (its whole namespace, matched
    /// canonically)?
    pub claims: fn(&str) -> bool,
    pub answer: DoorAnswer,
    /// The largest body the door reads.
    pub max_body: u64,
    /// One deadline over the whole body.
    pub body_deadline: std::time::Duration,
}

/// Read a door request's body per the hook's rules.
async fn door_body<R: AsyncRead + Unpin>(rd: &mut Reader<R>, head: &RequestHead, hook: &DoorHook) -> DoorBody {
    if head.upgrade {
        return DoorBody::Upgrade;
    }
    match head.body {
        Body::None => DoorBody::Bytes(Vec::new()),
        Body::Chunked => DoorBody::LengthRequired,
        Body::Length(n) if n > hook.max_body => DoorBody::TooLarge,
        Body::Length(n) => {
            let mut out: Vec<u8> = Vec::with_capacity(n as usize);
            match tokio::time::timeout(hook.body_deadline, rd.copy_exact(n, &mut out)).await {
                Ok(Ok(())) => DoorBody::Bytes(out),
                Ok(Err(_)) => DoorBody::Cut,
                Err(_) => DoorBody::Timeout,
            }
        }
    }
}

/// The door's call for one parsed request (its body read).
async fn door_call<R: AsyncRead + Unpin>(rd: &mut Reader<R>, head: &RequestHead, hook: &DoorHook, visitor: Option<IpAddr>) -> DoorCall {
    let body = door_body(rd, head, hook).await;
    DoorCall {
        method: head.method.clone(),
        path: head.path.clone(),
        host: head.host.clone(),
        origin: head.origin.clone(),
        content_type: head.content_type.clone(),
        user_agent: head.user_agent.clone(),
        visitor,
        body,
    }
}

/// The target of the first request line in `bytes` (`None` when there
/// isn't a whole line yet).
pub fn first_target(bytes: &[u8]) -> Option<String> {
    let end = bytes.windows(2).position(|w| w == b"\r\n")?;
    let line = std::str::from_utf8(&bytes[..end]).ok()?;
    line.split(' ').nth(1).map(str::to_string)
}

/// Serve a connection whose first request is the door's (read with
/// [`peek_head`]; `pre` is every byte read so far): parse it exactly as
/// the forwarder would (the same refusals), answer it, close. Nothing is
/// dialed.
pub async fn serve_door_first<S>(client: &mut S, pre: Vec<u8>, mode: Mode, hook: &DoorHook)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let rule = resolve(mode);
    let answer = {
        let mut rd = Reader::new(Replay::new(pre, &mut *client));
        match read_request(&mut rd, rule, &[], false).await {
            Ok(ReadRequest::Head(head)) if (hook.claims)(&head.path) => {
                let call = door_call(&mut rd, &head, hook, rule.visitor()).await;
                Some((hook.answer)(call).await)
            }
            Ok(ReadRequest::Refuse(status)) => Some(refusal(status)),
            // Not the door's after all, or the client left: nothing for
            // the App, nothing to say.
            _ => None,
        }
    };
    if let Some(bytes) = answer {
        let _ = client.write_all(&bytes).await;
    }
    let _ = client.shutdown().await;
}

#[derive(Debug)]
enum ReadRequest {
    /// The client closed between requests.
    Eof,
    Head(RequestHead),
    /// Answer this ourselves and stop (malformed, too large, not HTTP/1.x).
    Refuse(&'static str),
}

/// G2's gate for one App (0.46.6, `apps::guard`): called for every write
/// (`POST`/`PUT`/`PATCH`/`DELETE`) on a connection that carries a visitor
/// address; `Some(seconds)` = over the limit, K2 answers 429 itself.
pub type WriteGate = std::sync::Arc<dyn Fn(IpAddr) -> Option<u64> + Send + Sync>;

/// The methods G2 counts.
pub fn is_write(method: &str) -> bool {
    ["POST", "PUT", "PATCH", "DELETE"].iter().any(|m| method.eq_ignore_ascii_case(m))
}

/// K2's `429` for a visitor over G2 (the App never sees the request).
pub fn too_many(retry_after: u64) -> Vec<u8> {
    let body = format!("Too many requests from your address. Try again in {retry_after} seconds.\r\n");
    format!(
        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nRetry-After: {retry_after}\r\nX-K2-Guard: writes\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{body}",
        body.len(),
        k2_core::frame_policy::CONNECT_HEADER_LINES,
    )
    .into_bytes()
}

/// K2's own answer to a request it won't forward.
fn refusal(status: &str) -> Vec<u8> {
    let body = concat!(product_name!(), " could not forward this request.\r\n");
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{body}",
        body.len(),
        k2_core::frame_policy::CONNECT_HEADER_LINES,
    )
    .into_bytes()
}

/// Split a `Cookie` value: the pairs named in `strip` come out as `(name,
/// value)`, and the rest stays as the client sent it. Works on bytes: a site's
/// non-UTF-8 cookie passes through unchanged.
fn split_cookies(value: &[u8], strip: &[&str]) -> (Vec<u8>, Vec<(String, String)>) {
    let mut kept: Vec<u8> = Vec::with_capacity(value.len());
    let mut taken = Vec::new();
    for part in value.split(|&b| b == b';') {
        let part = part.trim_ascii();
        if part.is_empty() {
            continue;
        }
        let (name, val) = match part.iter().position(|&b| b == b'=') {
            Some(i) => (part[..i].trim_ascii(), part[i + 1..].trim_ascii()),
            None => (part, &part[..0]),
        };
        let name_s = String::from_utf8_lossy(name);
        if strip.iter().any(|s| s.eq_ignore_ascii_case(&name_s)) {
            taken.push((name_s.to_string(), String::from_utf8_lossy(val).to_string()));
        } else {
            if !kept.is_empty() {
                kept.extend_from_slice(b"; ");
            }
            kept.extend_from_slice(part);
        }
    }
    (kept, taken)
}

fn comma_tokens(v: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(v).split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
}

/// Rewrite one parsed request, taking the `strip` cookies out of it.
/// `Err(status)` refuses it.
fn rewrite_request(req: &httparse::Request, rule: Rule, strip: &[&str]) -> Result<RequestHead, &'static str> {
    let method = req.method.ok_or("400 Bad Request")?;
    let path = req.path.ok_or("400 Bad Request")?;
    let minor = req.version.ok_or("400 Bad Request")?;
    if method.eq_ignore_ascii_case("CONNECT") {
        return Err("400 Bad Request");
    }
    let mut out = Vec::with_capacity(512);
    out.extend_from_slice(format!("{method} {path} HTTP/1.{minor}\r\n").as_bytes());
    let mut te: Vec<String> = Vec::new();
    let mut cl: Vec<String> = Vec::new();
    let mut connection: Vec<String> = Vec::new();
    let mut has_upgrade = false;
    let mut host: Option<String> = None;
    let mut taken_cookies = Vec::new();
    let mut origin: Option<String> = None;
    let mut accept: Option<String> = None;
    let mut sec_fetch_dest: Option<String> = None;
    let mut content_type: Option<String> = None;
    let mut user_agent: Option<String> = None;
    for h in req.headers.iter() {
        let norm = normalized(h.name);
        let underscored = h.name.contains('_');
        match norm.as_str() {
            "transfer-encoding" | "content-length" | "connection" if underscored => {
                // A framing header spelled with `_`: some stacks fold it,
                // some don't — refuse rather than guess.
                return Err("400 Bad Request");
            }
            "transfer-encoding" => te.extend(comma_tokens(h.value)),
            "content-length" => cl.push(String::from_utf8_lossy(h.value).trim().to_string()),
            "connection" => connection.extend(comma_tokens(h.value)),
            n if rule.drops(n) => {}
            "cookie" if !strip.is_empty() => {
                let (kept, taken) = split_cookies(h.value, strip);
                taken_cookies.extend(taken);
                if !kept.is_empty() {
                    out.extend_from_slice(h.name.as_bytes());
                    out.extend_from_slice(b": ");
                    out.extend_from_slice(&kept);
                    out.extend_from_slice(b"\r\n");
                }
            }
            n => {
                let text = || String::from_utf8_lossy(h.value).trim().to_string();
                match n {
                    "upgrade" => has_upgrade = true,
                    "host" => host = Some(text()),
                    "origin" => origin = Some(text()),
                    "accept" => accept = Some(text()),
                    "sec-fetch-dest" => sec_fetch_dest = Some(text()),
                    "content-type" => content_type = Some(text()),
                    "user-agent" => user_agent = Some(text()),
                    _ => {}
                }
                out.extend_from_slice(h.name.as_bytes());
                out.extend_from_slice(b": ");
                out.extend_from_slice(h.value);
                out.extend_from_slice(b"\r\n");
            }
        }
    }
    let body = if !te.is_empty() {
        let chunked = te.iter().filter(|t| t.eq_ignore_ascii_case("chunked")).count();
        let last_chunked = te.last().is_some_and(|t| t.eq_ignore_ascii_case("chunked"));
        if minor == 0 || !cl.is_empty() || chunked != 1 || !last_chunked {
            return Err("400 Bad Request");
        }
        out.extend_from_slice(format!("Transfer-Encoding: {}\r\n", te.join(", ")).as_bytes());
        Body::Chunked
    } else if !cl.is_empty() {
        let first = cl[0].clone();
        if first.is_empty() || first.len() > 18 || !first.bytes().all(|b| b.is_ascii_digit()) || cl.iter().any(|v| *v != first) {
            return Err("400 Bad Request");
        }
        let n: u64 = first.parse().map_err(|_| "400 Bad Request")?;
        out.extend_from_slice(format!("Content-Length: {n}\r\n").as_bytes());
        if n == 0 {
            Body::None
        } else {
            Body::Length(n)
        }
    } else {
        Body::None
    };
    // A client can't name K2's headers as hop-by-hop either.
    connection.retain(|t| !rule.drops(&normalized(t)));
    let upgrade = has_upgrade && connection.iter().any(|t| t.eq_ignore_ascii_case("upgrade"));
    if !connection.is_empty() {
        out.extend_from_slice(format!("Connection: {}\r\n", connection.join(", ")).as_bytes());
    }
    if let Some(ip) = rule.visitor() {
        out.extend_from_slice(format!("{HEADER}: {ip}\r\nX-Forwarded-For: {ip}\r\nX-Real-IP: {ip}\r\n").as_bytes());
    }
    if let Rule::Https(_) = rule {
        out.extend_from_slice(b"X-Forwarded-Proto: https\r\n");
    }
    out.extend_from_slice(b"\r\n");
    Ok(RequestHead {
        bytes: out,
        body,
        is_head: method.eq_ignore_ascii_case("HEAD"),
        upgrade,
        method: method.to_string(),
        path: path.to_string(),
        host,
        taken_cookies,
        origin,
        accept,
        sec_fetch_dest,
        content_type,
        user_agent,
        raw: Vec::new(),
        head_len: 0,
    })
}

/// `keep_raw`: keep the head as sent in [`RequestHead::raw`] (a [`Divert`]).
async fn read_request<R: AsyncRead + Unpin>(rd: &mut Reader<R>, rule: Rule, strip: &[&str], keep_raw: bool) -> io::Result<ReadRequest> {
    loop {
        if !rd.data().is_empty() {
            let mut headers = [httparse::EMPTY_HEADER; MAX_REQ_HEADERS];
            let mut req = httparse::Request::new(&mut headers);
            match req.parse(rd.data()) {
                Ok(httparse::Status::Complete(n)) if n > MAX_HEAD => {
                    rd.consume(n);
                    return Ok(ReadRequest::Refuse("431 Request Header Fields Too Large"));
                }
                Ok(httparse::Status::Complete(n)) => {
                    let out = rewrite_request(&req, rule, strip);
                    let raw = if keep_raw { rd.data()[..n].to_vec() } else { Vec::new() };
                    rd.consume(n);
                    return Ok(match out {
                        Ok(h) => ReadRequest::Head(RequestHead { raw, head_len: n, ..h }),
                        Err(status) => ReadRequest::Refuse(status),
                    });
                }
                Ok(httparse::Status::Partial) => {
                    if rd.data().len() > MAX_HEAD {
                        return Ok(ReadRequest::Refuse("431 Request Header Fields Too Large"));
                    }
                }
                Err(httparse::Error::TooManyHeaders) => {
                    return Ok(ReadRequest::Refuse("431 Request Header Fields Too Large"));
                }
                Err(_) => return Ok(ReadRequest::Refuse("400 Bad Request")),
            }
        }
        if rd.fill().await? == 0 {
            // EOF between requests (or mid-head: nothing was forwarded).
            return Ok(ReadRequest::Eof);
        }
    }
}

/// What the response side expects next, in request order.
#[derive(Debug, Clone)]
enum Expect {
    /// `draft`: the request's log row, when the connection has a
    /// [`RequestSink`].
    Response { head: bool, upgrade: bool, draft: Option<Arc<Draft>> },
    /// K2's own answer (a refusal, or a [`LocalAnswer`]): written after the
    /// responses before it, then the connection closes.
    Own(Vec<u8>, Option<Arc<Draft>>),
    /// A request a [`Divert`] claimed: the responses before it are written,
    /// then the forwarder stops with the client still open.
    Divert,
}

struct Shared {
    queue: Mutex<VecDeque<Expect>>,
    pushed: Notify,
    /// What a [`Divert`] took: the claimed request's head as sent and every
    /// byte read after it.
    diverted: Mutex<Option<Vec<u8>>>,
    /// A switched WebSocket's close row: the response side puts it here
    /// before it lets the request side go raw; both count into it.
    ws_close: Mutex<Option<Arc<Draft>>>,
}

// ── the per-request log ──────────────────────────────────────────────

/// One request as the forwarder saw it, handed to a [`RequestSink`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestRecord {
    pub at_ms: i64,
    /// `""` when K2 refused a head it couldn't parse.
    pub method: String,
    /// The path only (`k2_core::app_requests::safe_path`).
    pub path: String,
    /// `0`: no response head came.
    pub status: u16,
    /// Set when K2 answered instead of the App
    /// (`k2_core::app_requests::codes`).
    pub k2_code: Option<&'static str>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub head_ms: Option<u64>,
    pub total_ms: u64,
    /// `client`, `app` or `k2` (K2 cut the connection), when the response
    /// didn't finish.
    pub closed_early: Option<&'static str>,
    /// `upgrade` / `close`: a WebSocket's two rows.
    pub ws: Option<&'static str>,
    /// The address K2 vouches for, never a header's (the sink keys it; it
    /// is never stored).
    pub visitor: Option<IpAddr>,
}

/// Where the forwarder hands each finished request. It runs on the
/// connection's task, so it must only queue (`apps::requests::record`).
pub type RequestSink = Arc<dyn Fn(RequestRecord) + Send + Sync>;

struct DraftState {
    status: u16,
    k2_code: Option<&'static str>,
    head_at: Option<Instant>,
    done: bool,
    cut: Option<&'static str>,
    ws: Option<&'static str>,
    /// A diverted request: K2's other door serves it; no row here.
    skip: bool,
}

/// One request's row in the making. It is handed to the sink when its
/// last holder lets go (the request side once the body is sent, the
/// response side once the response is), so a connection that ends any
/// way, a drain's cut included, still gives every row.
struct Draft {
    sink: RequestSink,
    at_ms: i64,
    started: Instant,
    method: String,
    path: String,
    visitor: Option<IpAddr>,
    bytes_in: Arc<AtomicU64>,
    bytes_out: Arc<AtomicU64>,
    st: Mutex<DraftState>,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Draft({} {})", self.method, self.path)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl Draft {
    fn new(sink: &RequestSink, method: &str, target: &str, visitor: Option<IpAddr>) -> Arc<Self> {
        Arc::new(Draft {
            sink: sink.clone(),
            at_ms: now_ms(),
            started: Instant::now(),
            method: method.to_string(),
            path: if target.is_empty() { String::new() } else { k2_core::app_requests::safe_path(target) },
            visitor,
            bytes_in: Arc::new(AtomicU64::new(0)),
            bytes_out: Arc::new(AtomicU64::new(0)),
            st: Mutex::new(DraftState { status: 0, k2_code: None, head_at: None, done: false, cut: None, ws: None, skip: false }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, DraftState> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The final response head arrived.
    fn head(&self, status: u16) {
        let mut st = self.state();
        st.status = status;
        st.head_at = Some(Instant::now());
    }

    fn done(&self) {
        self.state().done = true;
    }

    /// Who ended it early (the first to say so wins).
    fn cut(&self, who: &'static str) {
        let mut st = self.state();
        if st.cut.is_none() {
            st.cut = Some(who);
        }
    }

    /// K2's own whole answer was written.
    fn own(&self, bytes: &[u8]) {
        self.bytes_out.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.head(status_of(bytes));
        self.done();
    }

    /// The upgrade row is done; the close row starts now.
    fn switched(&self) -> Arc<Draft> {
        {
            let mut st = self.state();
            st.ws = Some("upgrade");
            st.done = true;
        }
        Arc::new(Draft {
            sink: self.sink.clone(),
            at_ms: now_ms(),
            started: Instant::now(),
            method: self.method.clone(),
            path: self.path.clone(),
            visitor: self.visitor,
            bytes_in: Arc::new(AtomicU64::new(0)),
            bytes_out: Arc::new(AtomicU64::new(0)),
            st: Mutex::new(DraftState { status: 101, k2_code: None, head_at: None, done: false, cut: None, ws: Some("close"), skip: false }),
        })
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let st = self.st.get_mut().unwrap_or_else(|p| p.into_inner());
        if st.skip {
            return;
        }
        let rec = RequestRecord {
            at_ms: self.at_ms,
            method: std::mem::take(&mut self.method),
            path: std::mem::take(&mut self.path),
            status: st.status,
            k2_code: st.k2_code,
            bytes_in: self.bytes_in.load(Ordering::Relaxed),
            bytes_out: self.bytes_out.load(Ordering::Relaxed),
            head_ms: st.head_at.map(|t| t.saturating_duration_since(self.started).as_millis() as u64),
            total_ms: self.started.elapsed().as_millis() as u64,
            closed_early: if st.done { None } else { Some(st.cut.unwrap_or("k2")) },
            ws: st.ws,
            visitor: self.visitor,
        };
        (self.sink)(rec);
    }
}

/// `draft` with K2's code (K2 answers this request itself).
fn coded(draft: Option<Arc<Draft>>, code: &'static str) -> Option<Arc<Draft>> {
    if let Some(d) = &draft {
        d.state().k2_code = Some(code);
    }
    draft
}

/// The status of a whole response K2 wrote (`HTTP/1.1 NNN …`).
fn status_of(bytes: &[u8]) -> u16 {
    bytes.get(9..12).and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// K2's code for one of its refusals.
fn refusal_code(status: &str) -> &'static str {
    if status.starts_with("431") {
        k2_core::app_requests::codes::HEAD_TOO_LARGE
    } else {
        k2_core::app_requests::codes::BAD_REQUEST
    }
}

/// Who a request-side error points at, as K2 saw it: the client stopped
/// sending (or sent garbage), or the App stopped taking it.
fn request_error_side(e: &io::Error) -> &'static str {
    match e.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => "client",
        _ => "app",
    }
}

/// Who a response-side error points at: the App stopped sending (or sent
/// garbage), or the client stopped taking it.
fn response_error_side(e: &io::Error) -> &'static str {
    match e.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData => "app",
        _ => "client",
    }
}

/// A writer that counts what it writes (bytes after an upgrade, or a body
/// read to the close).
struct Counting<'a, W> {
    w: &'a mut W,
    n: &'a AtomicU64,
}

impl<W: AsyncWrite + Unpin> AsyncWrite for Counting<'_, W> {
    fn poll_write(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &[u8]) -> std::task::Poll<io::Result<usize>> {
        let me = self.get_mut();
        let r = std::pin::Pin::new(&mut *me.w).poll_write(cx, buf);
        if let std::task::Poll::Ready(Ok(k)) = &r {
            me.n.fetch_add(*k as u64, Ordering::Relaxed);
        }
        r
    }
    fn poll_flush(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut *self.get_mut().w).poll_flush(cx)
    }
    fn poll_shutdown(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut *self.get_mut().w).poll_shutdown(cx)
    }
}

impl Shared {
    fn push(&self, e: Expect) {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).push_back(e);
        self.pushed.notify_one();
    }

    fn front(&self) -> Option<Expect> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).front().cloned()
    }

    fn pop(&self) -> Option<Expect> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).pop_front()
    }
}

/// Upgrade decisions: `(upgrade requests decided so far, last one switched)`.
type Decision = (u64, bool);

/// Client → upstream: every request rewritten; one K2 answers itself
/// ([`LocalAnswer`]) ends the request side.
async fn requests<R, W>(
    mut rd: Reader<R>,
    mut up: W,
    mode: Mode,
    shared: &Shared,
    mut decided: watch::Receiver<Decision>,
    local: Option<&LocalAnswer>,
    gate: Option<&WriteGate>,
    access: Option<&GateHooks>,
    door: Option<&DoorHook>,
    divert: Option<&Divert>,
    log: Option<&RequestSink>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    use k2_core::app_requests::codes;
    let strip: &[&str] = access.map_or(&[], |a| a.strip_cookies);
    let mut rule: Option<Rule> = None;
    let mut upgrades = 0u64;
    loop {
        // Resolve once, when the first request is here (a hop is
        // registered before any byte is written to it).
        if rule.is_none() && rd.data().is_empty() && rd.fill().await? == 0 {
            let _ = up.shutdown().await;
            return Ok(());
        }
        let r = *rule.get_or_insert_with(|| resolve(mode));
        rd.meter = None;
        let mut head = match read_request(&mut rd, r, strip, divert.is_some()).await? {
            ReadRequest::Eof => {
                let _ = up.shutdown().await;
                return Ok(());
            }
            ReadRequest::Refuse(status) => {
                let draft = coded(log.map(|s| Draft::new(s, "", "", r.visitor())), refusal_code(status));
                shared.push(Expect::Own(refusal(status), draft));
                return Ok(());
            }
            ReadRequest::Head(h) => h,
        };
        // This request's log row: its head and body count as they're read.
        let draft = log.map(|s| {
            let d = Draft::new(s, &head.method, &head.path, r.visitor());
            d.bytes_in.fetch_add(head.head_len as u64, Ordering::Relaxed);
            d
        });
        rd.meter = draft.as_ref().map(|d| d.bytes_in.clone());
        // The sign-in door (0.46.9): first, on every request, any method.
        // Its body is read here and never forwarded.
        if let Some(door) = door {
            if (door.claims)(&head.path) {
                let call = door_call(&mut rd, &head, door, r.visitor()).await;
                shared.push(Expect::Own((door.answer)(call).await, coded(draft, codes::SIGN_IN_DOOR)));
                return Ok(());
            }
        }
        // K2's other doors on an App's host (0.46.10): nothing of a claimed
        // request moves; it and everything after it go back to the caller.
        if let Some(divert) = divert {
            if divert(&head.raw) {
                if let Some(d) = &draft {
                    d.state().skip = true;
                }
                let mut rest = std::mem::take(&mut head.raw);
                rest.extend_from_slice(rd.data());
                *shared.diverted.lock().unwrap_or_else(|p| p.into_inner()) = Some(rest);
                shared.push(Expect::Divert);
                return Ok(());
            }
        }
        // K2's gate on a published site: before anything of this request
        // moves. Every request on the connection comes through here.
        if let Some(access) = access {
            if let GateVerdict::Answer(bytes) = (access.gate)(head.gate_request(r.visitor())).await {
                shared.push(Expect::Own(bytes, coded(draft, codes::SITE_GATE)));
                return Ok(());
            }
        }
        // G2 (0.46.6): a write over the visitor's limit is answered by K2
        // (429 + Retry-After) and never reaches the App. Only where K2
        // knows the visitor (`Rule::Set(Some(ip))`), never from a header.
        if let (Some(gate), Some(ip)) = (gate, r.visitor()) {
            if is_write(&head.method) {
                if let Some(retry) = gate(ip) {
                    shared.push(Expect::Own(too_many(retry), coded(draft, codes::TOO_MANY_WRITES)));
                    return Ok(());
                }
            }
        }
        // A body-less GET/HEAD K2 answers itself never reaches the App (a
        // request with a body passes on unchanged).
        if let Some(answer) = local {
            if head.body == Body::None && !head.upgrade {
                if let Some(bytes) = answer(&head.method, &head.path, head.host.as_deref()) {
                    shared.push(Expect::Own(bytes, coded(draft, codes::K2_ANSWER)));
                    return Ok(());
                }
            }
        }
        shared.push(Expect::Response { head: head.is_head, upgrade: head.upgrade, draft: draft.clone() });
        let sent: io::Result<()> = async {
            up.write_all(&head.bytes).await?;
            match head.body {
                Body::None => {}
                Body::Length(n) => rd.copy_exact(n, &mut up).await?,
                Body::Chunked => copy_chunked(&mut rd, &mut up, Some(r)).await?,
            }
            up.flush().await
        }
        .await;
        rd.meter = None;
        if let Err(e) = sent {
            if let Some(d) = &draft {
                d.cut(request_error_side(&e));
            }
            return Err(e);
        }
        // The request side is done with this row; the response side holds it.
        drop(draft);
        if head.upgrade {
            upgrades += 1;
            let switched = match decided.wait_for(|d| d.0 >= upgrades).await {
                Ok(d) => d.1,
                // The response side is gone: the connection is ending.
                Err(_) => return Ok(()),
            };
            if switched {
                let close = shared.ws_close.lock().unwrap_or_else(|p| p.into_inner()).take();
                rd.meter = close.as_ref().map(|c| c.bytes_in.clone());
                let res = rd.copy_rest(&mut up).await;
                if let Some(c) = &close {
                    match &res {
                        Ok(()) => c.done(),
                        Err(e) => c.cut(request_error_side(e)),
                    }
                }
                res?;
                let _ = up.shutdown().await;
                return Ok(());
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RespBody {
    None,
    Length(u64),
    Chunked,
    UntilClose,
}

struct ResponseHead {
    len: usize,
    status: u16,
    body: RespBody,
}

/// Parse a response head at the start of `buf`. `Ok(None)`: need more.
fn parse_response(buf: &[u8], to_head: bool) -> io::Result<Option<ResponseHead>> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_RESP_HEADERS];
    let mut resp = httparse::Response::new(&mut headers);
    let len = match resp.parse(buf) {
        Ok(httparse::Status::Complete(n)) => n,
        Ok(httparse::Status::Partial) if buf.len() <= MAX_HEAD => return Ok(None),
        Ok(httparse::Status::Partial) => return Err(bad("response head too large")),
        Err(e) => return Err(bad(&format!("response head: {e}"))),
    };
    let status = resp.code.ok_or_else(|| bad("response without a status"))?;
    let mut te: Vec<String> = Vec::new();
    let mut cl: Option<String> = None;
    for h in resp.headers.iter() {
        if h.name.eq_ignore_ascii_case("transfer-encoding") {
            te.extend(comma_tokens(h.value));
        } else if h.name.eq_ignore_ascii_case("content-length") {
            let v = String::from_utf8_lossy(h.value).trim().to_string();
            if cl.as_ref().is_some_and(|c| *c != v) {
                return Err(bad("conflicting Content-Length"));
            }
            cl = Some(v);
        }
    }
    let body = if to_head || (100..200).contains(&status) || status == 204 || status == 304 {
        RespBody::None
    } else if !te.is_empty() {
        if te.last().is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
            RespBody::Chunked
        } else {
            RespBody::UntilClose
        }
    } else if let Some(v) = cl {
        RespBody::Length(v.parse().map_err(|_| bad("bad Content-Length"))?)
    } else {
        RespBody::UntilClose
    };
    Ok(Some(ResponseHead { len, status, body }))
}

/// Upstream → client: responses forwarded as they are, framed so a `101`
/// to an upgrade request is seen.
async fn responses<R, W>(mut rd: Reader<R>, mut cw: W, shared: &Shared, decide: watch::Sender<Decision>, lines: &[u8]) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut decided = 0u64;
    loop {
        let expect = match shared.front() {
            Some(Expect::Own(bytes, draft)) => {
                let wrote = cw.write_all(&bytes).await;
                if let Some(d) = &draft {
                    match &wrote {
                        Ok(()) => d.own(&bytes),
                        Err(_) => d.cut("client"),
                    }
                }
                wrote?;
                let _ = cw.shutdown().await;
                return Ok(());
            }
            Some(Expect::Divert) => {
                cw.flush().await?;
                return Ok(());
            }
            Some(e) => Some(e),
            None if rd.data().is_empty() => {
                tokio::select! {
                    _ = shared.pushed.notified() => continue,
                    n = rd.fill() => {
                        if n? == 0 {
                            let _ = cw.shutdown().await;
                            return Ok(());
                        }
                        continue;
                    }
                }
            }
            // Bytes nobody asked for (e.g. a 408 before closing).
            None => None,
        };
        let (to_head, upgrade, draft) = match &expect {
            Some(Expect::Response { head, upgrade, draft }) => (*head, *upgrade, draft.clone()),
            _ => (false, false, None),
        };
        rd.meter = draft.as_ref().map(|d| d.bytes_out.clone());
        let head = loop {
            if !rd.data().is_empty() {
                match parse_response(rd.data(), to_head) {
                    Ok(Some(h)) => break h,
                    Ok(None) => {}
                    Err(_) => {
                        // Can't frame it: pass the rest through as is. The
                        // request side keeps rewriting what the client sends.
                        if let Some(d) = &draft {
                            d.cut("app");
                        }
                        rd.copy_rest(&mut cw).await?;
                        let _ = cw.shutdown().await;
                        return Ok(());
                    }
                }
            }
            let n = match rd.fill().await {
                Ok(n) => n,
                Err(e) => {
                    if let Some(d) = &draft {
                        d.cut("app");
                    }
                    return Err(e);
                }
            };
            if n == 0 {
                // The App closed before (all of) its answer.
                if let Some(d) = &draft {
                    d.cut("app");
                }
                if !rd.data().is_empty() {
                    cw.write_all(rd.data()).await?;
                }
                let _ = cw.shutdown().await;
                return Ok(());
            }
        };
        // `lines` go on real answers and a `101`, not on interim `1xx`s.
        let wrote: io::Result<()> = async {
            if lines.is_empty() || ((100..200).contains(&head.status) && head.status != 101) {
                cw.write_all(&rd.data()[..head.len]).await?;
            } else {
                // A parsed head ends in the blank line: the lines go before it.
                let (fields, blank) = rd.data()[..head.len].split_at(head.len - 2);
                cw.write_all(fields).await?;
                cw.write_all(lines).await?;
                cw.write_all(blank).await?;
                if let Some(d) = &draft {
                    d.bytes_out.fetch_add(lines.len() as u64, Ordering::Relaxed);
                }
            }
            Ok::<(), io::Error>(())
        }
        .await;
        if let Err(e) = wrote {
            if let Some(d) = &draft {
                d.cut("client");
            }
            return Err(e);
        }
        rd.consume(head.len);
        if head.status == 101 && upgrade {
            shared.pop();
            // The upgrade's row ends here; the close row runs until the
            // socket does.
            let close = draft.as_ref().map(|d| {
                d.head(101);
                d.switched()
            });
            drop(draft);
            drop(expect);
            *shared.ws_close.lock().unwrap_or_else(|p| p.into_inner()) = close.clone();
            decided += 1;
            let _ = decide.send((decided, true));
            cw.flush().await?;
            rd.meter = close.as_ref().map(|c| c.bytes_out.clone());
            let res = rd.copy_rest(&mut cw).await;
            if let Some(c) = &close {
                match &res {
                    Ok(()) => c.done(),
                    Err(e) => c.cut(response_error_side(e)),
                }
            }
            res?;
            let _ = cw.shutdown().await;
            return Ok(());
        }
        if (100..200).contains(&head.status) {
            // Interim (100 Continue, 103 Early Hints; a 101 nobody asked
            // to upgrade to is passed on and the real response awaited).
            cw.flush().await?;
            continue;
        }
        if let Some(d) = &draft {
            d.head(head.status);
        }
        if expect.is_some() {
            shared.pop();
        }
        let body: io::Result<()> = match head.body {
            RespBody::None => Ok(()),
            RespBody::Length(n) => rd.copy_exact(n, &mut cw).await,
            RespBody::Chunked => copy_chunked(&mut rd, &mut cw, None).await,
            RespBody::UntilClose => {
                let res = rd.copy_rest(&mut cw).await;
                if let Some(d) = &draft {
                    match &res {
                        Ok(()) => d.done(),
                        Err(e) => d.cut(response_error_side(e)),
                    }
                }
                res?;
                let _ = cw.shutdown().await;
                return Ok(());
            }
        };
        let body = match body {
            Ok(()) => cw.flush().await.map_err(|e| (e, "client")),
            Err(e) => {
                let side = response_error_side(&e);
                Err((e, side))
            }
        };
        if let Err((e, side)) = body {
            if let Some(d) = &draft {
                d.cut(side);
            }
            return Err(e);
        }
        if let Some(d) = &draft {
            d.done();
        }
        rd.meter = None;
        if upgrade {
            decided += 1;
            let _ = decide.send((decided, false));
        }
    }
}

/// Splice `client` ↔ `upstream`, rewriting every HTTP/1.1 request the
/// client sends (see the module docs). Ends when the upstream side is done,
/// or at once on a request framing error.
pub async fn forward<C, U>(client: C, upstream: U, mode: Mode) -> io::Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    forward_with(client, upstream, mode, None).await
}

/// [`forward`] with K2's own answers for some requests ([`LocalAnswer`]).
pub async fn forward_with<C, U>(client: C, upstream: U, mode: Mode, local: Option<LocalAnswer>) -> io::Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    forward_guarded(client, upstream, mode, local, None).await
}

/// [`forward`] with K2's gate in front of every request ([`GateHooks`]).
pub async fn forward_gated<C, U>(client: C, upstream: U, mode: Mode, hooks: GateHooks) -> io::Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    run_forward(client, upstream, mode, None, None, Some(&hooks), None, None, None).await.map(|_| ())
}

/// [`forward_with`] plus G2's write gate (`apps::guard::write_gate`).
pub async fn forward_guarded<C, U>(
    client: C,
    upstream: U,
    mode: Mode,
    local: Option<LocalAnswer>,
    gate: Option<WriteGate>,
) -> io::Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    run_forward(client, upstream, mode, local, gate, None, None, None, None).await.map(|_| ())
}

/// [`forward_guarded`] plus the sign-in door on every request
/// ([`DoorHook`], 0.46.9).
pub async fn forward_doored<C, U>(
    client: C,
    upstream: U,
    mode: Mode,
    local: Option<LocalAnswer>,
    gate: Option<WriteGate>,
    door: Option<DoorHook>,
) -> io::Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    run_forward(client, upstream, mode, local, gate, None, door.as_ref(), None, None).await.map(|_| ())
}

/// K2's other doors on an App's host (0.46.10, `apps::voice_door`): given a
/// complete request head exactly as the client sent it, is the request
/// K2's? Asked for every request on the connection after the sign-in door
/// ([`DoorHook`]) and before G2 and the local answers. Keep it cheap for the
/// App's own traffic: it runs on every request.
pub type Divert = std::sync::Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// [`forward_doored`] plus a [`Divert`] and the per-request log (`log`,
/// [`RequestSink`]). `Ok(Some(bytes))`: a request was
/// claimed. Nothing of it reached the App, every earlier response was
/// written, and the client is still open; `bytes` are the claimed head as
/// sent and everything read after it (replay them, then the client, with
/// [`Replay`]). `Ok(None)`: the connection ended as [`forward`] ends.
pub async fn forward_diverted<C, U>(
    client: C,
    upstream: U,
    mode: Mode,
    local: Option<LocalAnswer>,
    gate: Option<WriteGate>,
    door: Option<DoorHook>,
    divert: Option<Divert>,
    log: Option<RequestSink>,
) -> io::Result<Option<Vec<u8>>>
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    run_forward(client, upstream, mode, local, gate, None, door.as_ref(), divert.as_ref(), log.as_ref()).await
}

async fn run_forward<C, U>(
    client: C,
    upstream: U,
    mode: Mode,
    local: Option<LocalAnswer>,
    gate: Option<WriteGate>,
    access: Option<&GateHooks>,
    door: Option<&DoorHook>,
    divert: Option<&Divert>,
    log: Option<&RequestSink>,
) -> io::Result<Option<Vec<u8>>>
where
    C: AsyncRead + AsyncWrite + Unpin,
    U: AsyncRead + AsyncWrite + Unpin,
{
    let (cr, cw) = tokio::io::split(client);
    let (ur, uw) = tokio::io::split(upstream);
    let shared = Shared {
        queue: Mutex::new(VecDeque::new()),
        pushed: Notify::new(),
        diverted: Mutex::new(None),
        ws_close: Mutex::new(None),
    };
    let (decide, decided) = watch::channel::<Decision>((0, false));
    let req = requests(Reader::new(cr), uw, mode, &shared, decided, local.as_ref(), gate.as_ref(), access, door, divert, log);
    let lines = access.map_or(&[][..], |a| a.response_lines.as_slice());
    let resp = responses(Reader::new(ur), cw, &shared, decide, lines);
    tokio::pin!(req, resp);
    let r = tokio::select! {
        r = &mut resp => r,
        r = &mut req => match r {
            Ok(()) => resp.await,
            Err(e) => Err(e),
        },
    };
    r?;
    let diverted = shared.diverted.lock().unwrap_or_else(|p| p.into_inner()).take();
    Ok(diverted)
}

// ── the first request, before the App is dialed ──────────────────────

/// How long [`peek_head`] waits for a first request head.
pub const PEEK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// A connection's first request, read before the App is dialed.
#[derive(Debug)]
pub struct Peeked {
    /// Every byte read so far (the head and whatever followed it): replay
    /// them with [`Replay`] when the App is to answer.
    pub bytes: Vec<u8>,
    /// `(method, path and query, Host)` when the first head parsed and
    /// carries no body; `None` otherwise (the App answers).
    pub plain: Option<(String, String, Option<String>)>,
}

/// Read `client`'s first request head (at most [`MAX_HEAD`] bytes, by
/// [`PEEK_TIMEOUT`]). Never fails: whatever was read is in `bytes`, and
/// anything that isn't a body-less HTTP/1.x request head is `plain: None`.
pub async fn peek_head<S: AsyncRead + Unpin>(client: &mut S) -> Peeked {
    let mut bytes: Vec<u8> = Vec::new();
    let read = async {
        let mut tmp = [0u8; 4096];
        loop {
            {
                let mut headers = [httparse::EMPTY_HEADER; MAX_REQ_HEADERS];
                let mut req = httparse::Request::new(&mut headers);
                match req.parse(&bytes) {
                    Ok(httparse::Status::Complete(_)) => return,
                    Ok(httparse::Status::Partial) if bytes.len() <= MAX_HEAD => {}
                    _ => return,
                }
            }
            match client.read(&mut tmp).await {
                Ok(0) | Err(_) => return,
                Ok(n) => bytes.extend_from_slice(&tmp[..n]),
            }
        }
    };
    let _ = tokio::time::timeout(PEEK_TIMEOUT, read).await;
    let plain = {
        let mut headers = [httparse::EMPTY_HEADER; MAX_REQ_HEADERS];
        let mut req = httparse::Request::new(&mut headers);
        match req.parse(&bytes) {
            Ok(httparse::Status::Complete(_)) => {
                let mut host = None;
                let mut body = false;
                for h in req.headers.iter() {
                    match normalized(h.name).as_str() {
                        "host" => host = Some(String::from_utf8_lossy(h.value).trim().to_string()),
                        "transfer-encoding" => body = true,
                        "content-length" => body |= String::from_utf8_lossy(h.value).trim() != "0",
                        _ => {}
                    }
                }
                match (req.method, req.path, body) {
                    (Some(m), Some(p), false) => Some((m.to_string(), p.to_string(), host)),
                    _ => None,
                }
            }
            _ => None,
        }
    };
    Peeked { bytes, plain }
}

/// A connection's first request, read for K2's gate before anything is dialed.
#[derive(Debug)]
pub struct PeekedGate {
    /// Every byte read so far: replay them with [`Replay`] when the request
    /// goes on to the site.
    pub bytes: Vec<u8>,
    /// How many of `bytes` are the head. What follows is body or a pipelined
    /// request.
    pub head_len: usize,
    /// `None`: not a whole, well-formed HTTP/1.x request (nothing is dialed).
    pub req: Option<GateRequest>,
}

/// [`peek_head`] for the gate: the same parser and the same refusals the
/// forwarder uses, so the gate and the site's path can't read a request
/// differently.
pub async fn peek_gate_request<S: AsyncRead + Unpin>(client: &mut S, strip: &[&str], client_ip: Option<IpAddr>) -> PeekedGate {
    let bytes = peek_head(client).await.bytes;
    let parsed = {
        let mut headers = [httparse::EMPTY_HEADER; MAX_REQ_HEADERS];
        let mut req = httparse::Request::new(&mut headers);
        match req.parse(&bytes) {
            Ok(httparse::Status::Complete(n)) if n <= MAX_HEAD => {
                rewrite_request(&req, Rule::Set(client_ip), strip).ok().map(|h| (n, h.gate_request(client_ip)))
            }
            _ => None,
        }
    };
    match parsed {
        Some((head_len, req)) => PeekedGate { bytes, head_len, req: Some(req) },
        None => PeekedGate { bytes, head_len: 0, req: None },
    }
}

/// A stream that first yields bytes already read from it ([`peek_head`]).
pub struct Replay<'a, S> {
    pre: Vec<u8>,
    pos: usize,
    inner: &'a mut S,
}

impl<'a, S> Replay<'a, S> {
    pub fn new(pre: Vec<u8>, inner: &'a mut S) -> Self {
        Self { pre, pos: 0, inner }
    }

    /// The bytes given at [`Replay::new`] not read yet.
    pub fn unread(self) -> Vec<u8> {
        self.pre[self.pos..].to_vec()
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Replay<'_, S> {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        let me = self.get_mut();
        if me.pos < me.pre.len() {
            let n = (me.pre.len() - me.pos).min(buf.remaining());
            buf.put_slice(&me.pre[me.pos..me.pos + n]);
            me.pos += n;
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut *me.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Replay<'_, S> {
    fn poll_write(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &[u8]) -> std::task::Poll<io::Result<usize>> {
        std::pin::Pin::new(&mut *self.get_mut().inner).poll_write(cx, buf)
    }
    fn poll_flush(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut *self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut *self.get_mut().inner).poll_shutdown(cx)
    }
}

/// How long a test waits for anything.
#[cfg(test)]
const TEST_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(test)]
#[path = "client_ip_tests.rs"]
pub(crate) mod tests;
