//! Link previews (`prd-link-previews-v1`): the guarded fetcher (§4) that
//! reads a link's page head and picture once, for the sender, and turns
//! them into a [`LinkPreview`] plus K2's own JPEG.
//!
//! Every guard here is a bite in `tests.rs`:
//! 1. **Scheme and port.** `http`/`https` on the default port only (D8),
//!    no user name or password, at most 2048 characters.
//! 2. **Address vetting on every hop.** [`Destination::vet_bounded`]:
//!    resolve once, refuse the hop if any answer is blocked
//!    ([`k2_vault::hosts::is_blocked_ip`]) or one of this box's own, pin
//!    the client to the vetted answers (no second lookup, so no rebinding),
//!    air-gap first.
//! 3. **Redirects.** Followed here (the egress client never does), at most
//!    [`MAX_HOPS`], cross-origin allowed, every `Location` re-checked under
//!    rules 1 and 2 and the one-time-link test. Meta refresh and script redirects are never followed.
//! 4. **No identity.** No cookies (reqwest is built without them), no
//!    `Authorization`, no `Referer`, no `*_PROXY`. Our own fixed
//!    `User-Agent` ([`user_agent`]), `Accept-Encoding: identity`.
//! 5. **Time.** 3 s connect; the page (all hops and the body) 5 s; the
//!    picture another 5 s; the whole call 8 s. The body reader checks the
//!    deadline between reads. The system resolver has no timeout, so each
//!    lookup runs on a helper thread under a 2 s wait; the helper holds the
//!    call's fetch slot until the OS lookup returns, so stuck lookups never
//!    take more than [`MAX_SLOTS`] slots.
//! 6. **Size.** HTML: 1 MiB, stopping early at `</head>` or `<body>`.
//!    Picture: 5 MiB. A server that compresses anyway is decoded under the
//!    same cap on the decoded bytes.
//! 7. **What is parsed.** The head only, by tokens
//!    ([`k2_core::link_meta`]). Nothing is ever run.
//! 8. **Content types.** HTML gets a page preview, an `image/*` link an
//!    image-only one, anything else `not_a_page`.
//! 9. **Logging.** One line per fetch: caller kind, host, result, time.
//!
//! The picture is sniffed (PNG, JPEG, WebP, GIF first frame; never SVG),
//! decoded under limits inside the box-wide decode slot, turned upright,
//! stripped of metadata, shrunk to 600 px, flattened and re-encoded as a
//! JPEG of at most 64 KiB ([`k2_core::workspace::agent_look::reencode_jpeg`]).

pub mod budget;
pub mod cache;
pub mod routes;

use std::io::Read;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use k2_core::overlay::link_preview::{self as lp, LinkPreview, LinkPreviewImage};
use k2_core::workspace::agent_look::{reencode_jpeg, sniff_raster, JpegSpec};

use crate::egress::{self, BoundedLookup, Destination, EgressError, Purpose};

pub use crate::egress::Resolver;

/// Fetches at once across the daemon; past that the route answers `busy`.
pub const MAX_SLOTS: usize = 4;
/// Redirects followed per fetch (page and picture each).
pub const MAX_HOPS: usize = 3;
/// HTML read at most.
pub const HTML_CAP: usize = 1024 * 1024;
/// Picture bytes read at most.
pub const IMAGE_CAP: usize = 5 * 1024 * 1024;

/// The stored picture: ≤ 600 px, ≤ 64 KiB, from a source ≤ 4096 px, and
/// nothing under 32 px (a tracking pixel).
pub const PICTURE_JPEG: JpegSpec = JpegSpec {
    source_side: 4096,
    max_alloc: 64 * 1024 * 1024,
    sides: &[lp::MAX_IMAGE_SIDE, 480, 360, 240],
    max_bytes: 64 * 1024,
    min_side: 32,
};

const PAGE_ACCEPT: &str = "text/html,application/xhtml+xml,image/*;q=0.8";
const IMAGE_ACCEPT: &str = "image/png,image/jpeg,image/webp,image/gif;q=0.9";

/// Our own fixed `User-Agent`: the product name and `LinkPreview/1`. No
/// version (it would tell every site which release a box runs) and no
/// crawler token.
pub fn user_agent() -> String {
    format!("{} LinkPreview/1", k2_core::brand::PRODUCT_NAME)
}

/// A fetch that gave no preview. `hint` never holds a path or query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchError {
    pub code: &'static str,
    pub status: u16,
    /// For `no_preview`: `not_a_page`, `too_large`, `no_metadata`,
    /// `http_<status>`, `too_many_redirects`, `bad_redirect`.
    pub reason: Option<String>,
    pub hint: String,
}

impl FetchError {
    fn new(code: &'static str, status: u16, hint: impl Into<String>) -> Self {
        FetchError { code, status, reason: None, hint: hint.into() }
    }

    fn no_preview(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        FetchError { code: "no_preview", status: 422, hint: format!("no preview for this link ({reason})"), reason: Some(reason) }
    }

    fn timeout(host: &str) -> Self {
        FetchError::new("timeout", 504, format!("{host} took too long"))
    }

    fn upstream(host: &str) -> Self {
        FetchError::new("upstream_error", 502, format!("couldn't reach {host}"))
    }

    /// Our own wording (not the vault's): names nothing but the host.
    fn not_allowed(host_or_hint: &str) -> Self {
        let host = host_or_hint.split_whitespace().next().unwrap_or("");
        FetchError::new("address_not_allowed", 403, format!("{host} is a private or local address; links there get no preview"))
    }

    pub fn busy() -> Self {
        FetchError::new("busy", 503, "link previews are busy; try again in a moment")
    }

    /// The short code the log line and `linkPreviewRefused` carry.
    pub fn short(&self) -> &str {
        self.reason.as_deref().unwrap_or(self.code)
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.short(), self.hint)
    }
}

impl From<EgressError> for FetchError {
    fn from(e: EgressError) -> Self {
        match e.code {
            "address_not_allowed" => FetchError::not_allowed(&e.hint),
            "airgap" => FetchError::new("airgap", 403, "air-gap is on; this server fetches no link previews"),
            "timeout" => FetchError::new("timeout", 504, e.hint),
            "upstream_error" if e.status == 504 => FetchError::new("timeout", 504, e.hint),
            "bad_host" => FetchError::new("bad_url", 400, e.hint),
            _ => FetchError::new("upstream_error", 502, e.hint),
        }
    }
}

/// A picture K2 made: its own JPEG, size and ref (`lp:sha256-<hex>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub reference: String,
}

impl Picture {
    pub fn image_field(&self) -> LinkPreviewImage {
        LinkPreviewImage { reference: self.reference.clone(), width: self.width, height: self.height, mime: "image/jpeg".into() }
    }
}

/// A fetched preview. When there's a picture, `preview.image` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub preview: LinkPreview,
    pub picture: Option<Picture>,
}

/// The fetch slots ([`MAX_SLOTS`] daemon-wide).
pub struct Slots {
    max: usize,
    used: AtomicUsize,
}

/// One held slot; freed when the last holder (the call, or a lookup
/// helper it gave up on) drops it.
pub struct Slot(Arc<Slots>);

impl Slots {
    pub fn new(max: usize) -> Arc<Slots> {
        Arc::new(Slots { max, used: AtomicUsize::new(0) })
    }

    pub fn in_use(&self) -> usize {
        self.used.load(Ordering::SeqCst)
    }

    pub fn try_take(self: &Arc<Self>) -> Option<Slot> {
        let mut n = self.used.load(Ordering::SeqCst);
        loop {
            if n >= self.max {
                return None;
            }
            match self.used.compare_exchange(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return Some(Slot(self.clone())),
                Err(now) => n = now,
            }
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The time and size budget (§4.2 rules 5 and 6).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub page: Duration,
    pub image: Duration,
    pub total: Duration,
    pub dns: Duration,
    pub html_cap: usize,
    pub image_cap: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            page: Duration::from_secs(5),
            image: Duration::from_secs(5),
            total: Duration::from_secs(8),
            dns: Duration::from_secs(2),
            html_cap: HTML_CAP,
            image_cap: IMAGE_CAP,
        }
    }
}

/// The fetcher. One per daemon ([`Engine::global`]); tests build their own.
pub struct Engine {
    slots: Arc<Slots>,
    resolve: Resolver,
    limits: Limits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Page,
    Picture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Html,
    Image,
    Other,
}

struct Body {
    final_url: url::Url,
    kind: Kind,
    charset: Option<String>,
    bytes: Vec<u8>,
}

impl Engine {
    pub fn new(slots: Arc<Slots>, resolve: Resolver, limits: Limits) -> Engine {
        Engine { slots, resolve, limits }
    }

    /// The daemon's fetcher: [`MAX_SLOTS`] slots, the system resolver.
    pub fn global() -> &'static Engine {
        static E: OnceLock<Engine> = OnceLock::new();
        E.get_or_init(|| Engine::new(Slots::new(MAX_SLOTS), Arc::new(egress::system_lookup), Limits::default()))
    }

    pub fn slots(&self) -> &Arc<Slots> {
        &self.slots
    }

    /// [`Engine::fetch`] plus the one log line (rule 9): caller kind, host
    /// only, result, time taken.
    pub fn fetch_logged(&self, caller_kind: &str, raw: &str) -> Result<Fetched, FetchError> {
        let t = Instant::now();
        let r = self.fetch(raw);
        let host = url::Url::parse(raw.trim()).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "-".into());
        let result = match &r {
            Ok(f) if f.picture.is_some() => "ok".to_string(),
            Ok(_) => "ok_no_image".to_string(),
            Err(e) => e.short().to_string(),
        };
        k2_core::log_debug!("[link-preview] caller={caller_kind} host={host} result={result} ms={}", t.elapsed().as_millis());
        r
    }

    /// Fetch `raw` under every guard (blocking; run it on a blocking
    /// worker, never on the async runtime).
    pub fn fetch(&self, raw: &str) -> Result<Fetched, FetchError> {
        let url = check_link(raw)?;
        // F1: a link that looks one-time (a reset, an invite, a magic
        // sign-in) is never opened on the sender's behalf.
        if lp::looks_one_time(&url) {
            return Err(FetchError::no_preview("sensitive_link"));
        }
        let slot = Arc::new(self.slots.try_take().ok_or_else(FetchError::busy)?);
        let start = Instant::now();
        let total = start + self.limits.total;
        let page_deadline = (start + self.limits.page).min(total);
        let body = self.get(&url, Want::Page, page_deadline, &slot)?;
        match body.kind {
            Kind::Html => {
                let meta = k2_core::link_meta::parse(&body.bytes, body.charset.as_deref(), &body.final_url);
                let mut preview = LinkPreview::build(
                    raw,
                    meta.canonical.as_deref(),
                    meta.title.as_deref(),
                    meta.site_name.as_deref(),
                    meta.description.as_deref(),
                )
                .map_err(|e| FetchError::new("bad_url", 400, e.hint))?;
                let picture = meta.image.as_deref().and_then(|img| {
                    let deadline = (Instant::now() + self.limits.image).min(total);
                    self.picture(img, deadline, &slot)
                });
                if picture.is_none() && preview.title.is_none() && preview.description.is_none() {
                    return Err(FetchError::no_preview("no_metadata"));
                }
                preview.image = picture.as_ref().map(Picture::image_field);
                Ok(Fetched { preview, picture })
            }
            Kind::Image => {
                let picture = picture_from(&body.bytes).ok_or_else(|| FetchError::no_preview("not_a_page"))?;
                let mut preview =
                    LinkPreview::build(raw, None, None, None, None).map_err(|e| FetchError::new("bad_url", 400, e.hint))?;
                preview.image = Some(picture.image_field());
                Ok(Fetched { preview, picture: Some(picture) })
            }
            Kind::Other => Err(FetchError::no_preview("not_a_page")),
        }
    }

    /// The picture at `raw` (an `og:image`), or `None`: any refusal or
    /// failure just means no picture (the rest of the preview stands).
    fn picture(&self, raw: &str, deadline: Instant, slot: &Arc<Slot>) -> Option<Picture> {
        let url = check_link(raw).ok()?;
        let body = self.get(&url, Want::Picture, deadline, slot).ok()?;
        picture_from(&body.bytes)
    }

    /// One GET with its own redirect loop (rules 1–6).
    fn get(&self, start: &url::Url, want: Want, deadline: Instant, slot: &Arc<Slot>) -> Result<Body, FetchError> {
        let ua = user_agent();
        let accept = if want == Want::Page { PAGE_ACCEPT } else { IMAGE_ACCEPT };
        let mut url = start.clone();
        let mut hops = 0usize;
        loop {
            let host = url.host_str().unwrap_or("").to_string();
            // A name this box answers to (its tunnel name, a bound domain)
            // is the box itself, whatever it resolves to.
            if is_own_host(&host) {
                return Err(FetchError::not_allowed(&host));
            }
            let dest = self.vet(&url, deadline, slot)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(FetchError::timeout(&host));
            }
            let client = egress::client(Purpose::LinkPreview, &dest, remaining)?;
            let resp = client
                .get(url.clone())
                .header(reqwest::header::USER_AGENT, ua.as_str())
                .header(reqwest::header::ACCEPT, accept)
                .header(reqwest::header::ACCEPT_ENCODING, "identity")
                .send()
                .map_err(|e| if e.is_timeout() { FetchError::timeout(&host) } else { FetchError::upstream(&host) })?;
            let status = resp.status();
            if status.is_redirection() {
                let loc = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).map(str::to_string);
                if let Some(loc) = loc {
                    hops += 1;
                    if hops > MAX_HOPS {
                        return Err(FetchError::no_preview("too_many_redirects"));
                    }
                    let next = url.join(&loc).map_err(|_| FetchError::no_preview("bad_redirect"))?;
                    // Rule 1 again on the new hop; rule 2 runs at the top
                    // of the loop.
                    let next = check_link(next.as_str()).map_err(|_| FetchError::no_preview("bad_redirect"))?;
                    if url.scheme() == "https" && next.scheme() == "http" {
                        return Err(FetchError::no_preview("insecure_redirect"));
                    }
                    // F1 on every hop: a click-tracking or short link must
                    // never land on a reset, invite or sign-in page for us.
                    if lp::looks_one_time(&next) {
                        return Err(FetchError::no_preview("sensitive_link"));
                    }
                    url = next;
                    drop(resp);
                    continue;
                }
            }
            if !status.is_success() {
                return Err(FetchError::no_preview(format!("http_{}", status.as_u16())));
            }
            let ct = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let mime = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            let kind = if mime == "text/html" || mime == "application/xhtml+xml" {
                Kind::Html
            } else if mime.starts_with("image/") {
                Kind::Image
            } else {
                Kind::Other
            };
            let (cap, stop_at_head) = match (want, kind) {
                (Want::Page, Kind::Html) => (self.limits.html_cap, true),
                (Want::Page, Kind::Other) => return Err(FetchError::no_preview("not_a_page")),
                // A picture is sniffed by its bytes, whatever it claims.
                (Want::Page, Kind::Image) | (Want::Picture, _) => (self.limits.image_cap, false),
            };
            let bytes = read_capped(resp, cap, deadline, stop_at_head, &host)?;
            return Ok(Body { final_url: url, kind, charset: k2_core::link_meta::charset_from_content_type(&ct), bytes });
        }
    }

    /// Rule 2 for one hop, the name looked up on a helper thread under the
    /// DNS wait (and never past `deadline`).
    /// The helper thread holds the call's slot until the OS lookup
    /// returns, so an abandoned lookup keeps its slot and stuck lookups can
    /// never take more than [`MAX_SLOTS`].
    fn vet(&self, url: &url::Url, deadline: Instant, slot: &Arc<Slot>) -> Result<Destination, FetchError> {
        let wait = self.limits.dns.min(deadline.saturating_duration_since(Instant::now()));
        let hold: Arc<dyn Send + Sync> = slot.clone();
        let lookup = BoundedLookup { resolver: self.resolve.clone(), wait, hold };
        Ok(Destination::vet_bounded(url, &lookup, &known_public_ips())?)
    }
}

/// Is `host` one of this box's own names (`egress_proxy::is_own_name`)?
fn is_own_host(host: &str) -> bool {
    #[cfg(test)]
    if let Some(names) = test_box::OWN_NAMES.with(|n| n.borrow().clone()) {
        return names.iter().any(|n| n == host);
    }
    crate::apps::egress_proxy::is_own_name(host)
}

/// The box's known public addresses (a NAT keeps them off its
/// interfaces): the cached public IPv4 the mail checks record. Read at
/// most once a minute.
fn known_public_ips() -> Vec<IpAddr> {
    #[cfg(test)]
    if let Some(ips) = test_box::PUBLIC_IPS.with(|n| n.borrow().clone()) {
        return ips;
    }
    static CACHE: parking_lot::Mutex<Option<(Instant, Vec<IpAddr>)>> = parking_lot::Mutex::new(None);
    let mut c = CACHE.lock();
    if let Some((at, ips)) = c.as_ref() {
        if at.elapsed() < Duration::from_secs(60) {
            return ips.clone();
        }
    }
    let ips: Vec<IpAddr> = k2_core::db::try_shared()
        .and_then(|db| {
            let conn = db.lock();
            conn.query_row("SELECT public_ipv4 FROM mail_server WHERE id = 1", [], |r| r.get::<_, Option<String>>(0)).ok().flatten()
        })
        .and_then(|s| s.trim().parse::<IpAddr>().ok())
        .into_iter()
        .collect();
    *c = Some((Instant::now(), ips.clone()));
    ips
}

/// Test-only: this box's names and public IPs (thread-local).
#[cfg(test)]
pub(crate) mod test_box {
    use std::cell::RefCell;
    use std::net::IpAddr;

    thread_local! {
        pub(crate) static OWN_NAMES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
        pub(crate) static PUBLIC_IPS: RefCell<Option<Vec<IpAddr>>> = const { RefCell::new(None) };
    }

    pub(crate) fn set(names: Vec<String>, ips: Vec<IpAddr>) -> Guard {
        OWN_NAMES.with(|n| *n.borrow_mut() = Some(names));
        PUBLIC_IPS.with(|n| *n.borrow_mut() = Some(ips));
        Guard
    }

    pub(crate) struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            OWN_NAMES.with(|n| *n.borrow_mut() = None);
            PUBLIC_IPS.with(|n| *n.borrow_mut() = None);
        }
    }
}

/// Rule 1: `http`/`https`, the default port, no user name or password,
/// ≤ 2048 characters.
pub fn check_link(raw: &str) -> Result<url::Url, FetchError> {
    let u = lp::check_url(raw).map_err(|e| FetchError::new("bad_url", 400, e.hint))?;
    // `Url::port()` is `None` exactly when the port is the scheme's
    // default (an explicit `:443` on https is folded away).
    if let Some(p) = u.port() {
        if !test_port_allowed(p) {
            return Err(FetchError::new("port_not_allowed", 400, "only links on the default port get a preview"));
        }
    }
    Ok(u)
}

#[cfg(not(test))]
fn test_port_allowed(_port: u16) -> bool {
    false
}

#[cfg(test)]
fn test_port_allowed(port: u16) -> bool {
    test_ports::allowed(port)
}

/// Test-only: the fake upstreams live on random loopback ports, so a test
/// names the ports it may use (thread-local, like `egress::test_dns`).
#[cfg(test)]
pub(crate) mod test_ports {
    use std::cell::RefCell;

    thread_local! {
        static PORTS: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn allow(ports: &[u16]) -> Guard {
        PORTS.with(|p| p.borrow_mut().extend_from_slice(ports));
        Guard
    }

    pub(crate) fn allowed(port: u16) -> bool {
        PORTS.with(|p| p.borrow().contains(&port))
    }

    pub(crate) struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            PORTS.with(|p| p.borrow_mut().clear());
        }
    }
}

/// Sniff and re-encode a picture; `None` for anything that isn't a PNG,
/// JPEG, WebP or GIF K2 can decode within [`PICTURE_JPEG`].
pub fn picture_from(bytes: &[u8]) -> Option<Picture> {
    let format = sniff_raster(bytes)?;
    let j = reencode_jpeg(bytes, format, &PICTURE_JPEG).ok()?;
    Some(Picture { reference: lp::ref_for(&j.bytes), width: j.width, height: j.height, jpeg: j.bytes })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Coding {
    Identity,
    Gzip,
    Deflate,
}

fn coding(headers: &reqwest::header::HeaderMap) -> Option<Coding> {
    let mut out = Coding::Identity;
    for v in headers.get_all(reqwest::header::CONTENT_ENCODING) {
        for part in v.to_str().ok()?.split(',') {
            let c = match part.trim().to_ascii_lowercase().as_str() {
                "" | "identity" => continue,
                "gzip" | "x-gzip" => Coding::Gzip,
                "deflate" => Coding::Deflate,
                _ => return None,
            };
            if out != Coding::Identity {
                return None;
            }
            out = c;
        }
    }
    Some(out)
}

/// Has the head ended in `buf` (a `</head` or `<body`, any case), looking
/// only at bytes from `from` on (minus a tag's length of overlap)?
fn head_ended(buf: &[u8], from: usize) -> bool {
    let start = from.saturating_sub(6);
    buf[start..].windows(6).any(|w| w.eq_ignore_ascii_case(b"</head") || w[..5].eq_ignore_ascii_case(b"<body"))
}

/// Read at most `cap` decoded bytes before `deadline`. A body (decoded)
/// over `cap` is `too_large`, except that a page whose head ended inside
/// the cap stops there (rule 6).
fn read_capped(resp: reqwest::blocking::Response, cap: usize, deadline: Instant, stop_at_head: bool, host: &str) -> Result<Vec<u8>, FetchError> {
    let coding = coding(resp.headers()).ok_or_else(|| FetchError::upstream(host))?;
    let mut reader: Box<dyn Read> = match coding {
        Coding::Identity => Box::new(resp),
        Coding::Gzip => Box::new(flate2::read::GzDecoder::new(resp)),
        Coding::Deflate => Box::new(flate2::read::ZlibDecoder::new(resp)),
    };
    let mut body = Vec::new();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        if Instant::now() >= deadline {
            return Err(FetchError::timeout(host));
        }
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let inner = e.get_ref().and_then(|x| x.downcast_ref::<reqwest::Error>());
                if inner.is_some_and(|r| r.is_timeout()) || e.kind() == std::io::ErrorKind::TimedOut || Instant::now() >= deadline {
                    return Err(FetchError::timeout(host));
                }
                return Err(FetchError::upstream(host));
            }
        };
        if n == 0 {
            return Ok(body);
        }
        let before = body.len();
        body.extend_from_slice(&buf[..n.min(cap + 1 - before.min(cap + 1))]);
        if stop_at_head && head_ended(&body, before) {
            return Ok(body);
        }
        if body.len() > cap {
            return Err(FetchError::no_preview("too_large"));
        }
    }
}

#[cfg(test)]
mod tests;
