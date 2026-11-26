//! Link-preview fetcher bites (`prd-link-previews-v1` §8, B1–B15), the
//! parse-through-fetch path and the picture pipeline.
//!
//! The engine runs on the test thread (the `egress::test_dns` pins and
//! `test_ports` are thread-local). Every refusal is proven with a counting
//! listener that sees 0 accepts wherever one can exist. No test reaches
//! real DNS: pinned names are answered on this thread, and every engine
//! here has a resolver that counts its calls and answers "no such name".

use super::*;
use crate::egress::test_dns::{self, Answer};
use crate::egress::test_util::AirgapEnv;
use crate::egress::LookupError;
use crate::sources::fetch::tests::{http, Fake};
use std::io::Write as _;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;

const LOOP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// A resolver that never touches the network: counts calls, answers
/// "no such name".
fn no_dns() -> (Resolver, Arc<AtomicUsize>) {
    let n = Arc::new(AtomicUsize::new(0));
    let n2 = n.clone();
    (
        Arc::new(move |_h: &str, _p: u16| {
            n2.fetch_add(1, Ordering::SeqCst);
            Err(LookupError::Failed)
        }),
        n,
    )
}

fn engine() -> (Engine, Arc<AtomicUsize>) {
    let (r, n) = no_dns();
    (Engine::new(Slots::new(MAX_SLOTS), r, Limits::default()), n)
}

fn err(e: &Engine, url: &str) -> FetchError {
    match e.fetch(url) {
        Ok(f) => panic!("{url}: expected a refusal, got {:?}", f.preview),
        Err(e) => e,
    }
}

fn page(head: &str) -> Vec<u8> {
    http("200 OK", &[("Content-Type", "text/html; charset=utf-8")], format!("<!doctype html><html><head>{head}</head><body>x</body></html>").as_bytes())
}

/// A noisy PNG `w`×`h` (noise so the JPEG needs real size stepping).
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(w, h);
    let mut seed = 0x1234_5678u32;
    for p in img.pixels_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *p = image::Rgba([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8, 200]);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).expect("png");
    out.into_inner()
}

/// A smooth gradient PNG (compresses well: exact sizes are predictable).
fn smooth_png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w.max(1)) as u8, (y * 255 / h.max(1)) as u8, 128]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Png).expect("png");
    out.into_inner()
}

fn png_resp(bytes: &[u8]) -> Vec<u8> {
    http("200 OK", &[("Content-Type", "image/png")], bytes)
}

// ── B1–B4: address classes ───────────────────────────────────────────

#[test]
fn b1_every_blocked_literal_class_is_refused() {
    let _a = AirgapEnv::set(false);
    let (e, dns) = engine();
    let f = Fake::start(|_| page("<title>never</title>"));
    let _p = test_ports::allow(&[f.port]);
    let before = test_dns::lookups();
    for host in [
        "127.0.0.1", "10.0.0.1", "172.16.0.1", "192.168.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "224.0.0.1",
        "255.255.255.255", "240.0.0.1", "198.18.0.1", "[::1]", "[fe80::1]", "[fd00::1]", "[fd00:ec2::254]", "[ff02::1]",
        "[::]",
    ] {
        let x = err(&e, &format!("http://{host}/"));
        assert_eq!((x.code, x.status), ("address_not_allowed", 403), "{host}");
        assert!(!x.hint.contains('/'), "hint names only the host: {}", x.hint);
    }
    // The loopback one again on the listener's own port: still 0 accepts.
    let x = err(&e, &format!("http://127.0.0.1:{}/", f.port));
    assert_eq!(x.code, "address_not_allowed");
    assert_eq!(f.conns(), 0);
    assert_eq!(test_dns::lookups(), before, "literals never look anything up");
    assert_eq!(dns.load(Ordering::SeqCst), 0);
}

#[test]
fn b2_encoded_and_tunnelled_forms_are_refused() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let f = Fake::start(|_| page("<title>never</title>"));
    let p = f.port;
    let _ports = test_ports::allow(&[p]);
    for u in [
        format!("http://2130706433:{p}/"),
        format!("http://0x7f.1:{p}/"),
        format!("http://017700000001:{p}/"),
        format!("http://[::ffff:127.0.0.1]:{p}/"),
        "http://[::ffff:a9fe:a9fe]/".to_string(),
        "http://[64:ff9b::7f00:1]/".to_string(),
        "http://[2002:7f00:1::]/".to_string(),
        "http://[2002:a9fe:a9fe::]/".to_string(),
        "http://[2001::1]/".to_string(),
        "http://[64:ff9b:1::808:808]/".to_string(),
        "http://[fec0::1]/".to_string(),
        "http://[::ffff:0:7f00:1]/".to_string(),
        "http://192.0.2.1/".to_string(),
    ] {
        let x = err(&e, &u);
        assert_eq!((x.code, x.status), ("address_not_allowed", 403), "{u}");
    }
    assert_eq!(f.conns(), 0);
}

#[test]
fn b3_names_resolving_private_or_mixed_are_refused() {
    let _a = AirgapEnv::set(false);
    let (e, dns) = engine();
    let f = Fake::start(|_| page("<title>never</title>"));
    let _ports = test_ports::allow(&[f.port]);
    let _p1 = test_dns::pin("lan.test", vec![test_dns::plain("10.1.2.3".parse().unwrap())]);
    assert_eq!(err(&e, "http://lan.test/").code, "address_not_allowed");
    let _p2 = test_dns::pin("loop.test", vec![test_dns::plain(LOOP)]);
    assert_eq!(err(&e, &format!("http://loop.test:{}/", f.port)).code, "address_not_allowed");
    // One public and one private answer: any blocked answer refuses.
    let _p3 = test_dns::pin(
        "mixed.test",
        vec![Answer { ips: vec!["93.184.216.34".parse().unwrap(), "10.0.0.1".parse().unwrap()], skip_range: false, skip_own: false }],
    );
    assert_eq!(err(&e, "http://mixed.test/").code, "address_not_allowed");
    assert_eq!(f.conns(), 0);
    assert_eq!(dns.load(Ordering::SeqCst), 0, "pinned names never reach the resolver");
}

#[test]
fn b4_own_address_own_name_and_known_public_ip_are_refused() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let f = Fake::start(|_| page("<title>never</title>"));
    let _ports = test_ports::allow(&[f.port]);
    // Past the range check (as a public address would be), still this box.
    let _p = test_dns::pin("self.test", vec![Answer { ips: vec![LOOP], skip_range: true, skip_own: false }]);
    assert_eq!(err(&e, &format!("http://self.test:{}/", f.port)).code, "address_not_allowed");
    // A name this box answers to, and the box's NAT'd public IP.
    let _pub = test_dns::pin("nat.test", vec![test_dns::public(LOOP)]);
    let _pin2 = test_dns::pin("mybox.k2.test", vec![test_dns::public(LOOP)]);
    let _box = test_box::set(vec!["mybox.k2.test".into()], vec![LOOP]);
    assert_eq!(err(&e, &format!("http://mybox.k2.test:{}/", f.port)).code, "address_not_allowed");
    assert_eq!(err(&e, &format!("http://nat.test:{}/", f.port)).code, "address_not_allowed");
    assert_eq!(f.conns(), 0);
}

// ── B5–B7: redirects ─────────────────────────────────────────────────

#[test]
fn b5_redirect_to_loopback_or_metadata_is_refused() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let inner = Fake::start(|_| page("<title>secret</title>"));
    let target = format!("http://127.0.0.1:{}/admin", inner.port);
    let outer = Fake::start(move |head| {
        if head.starts_with("GET /meta") {
            http("302 Found", &[("Location", "http://169.254.169.254/latest/meta-data/")], b"")
        } else {
            http("302 Found", &[("Location", &target)], b"")
        }
    });
    let _ports = test_ports::allow(&[outer.port, inner.port]);
    let _p = test_dns::pin("pub.test", vec![test_dns::public(LOOP)]);
    let x = err(&e, &format!("http://pub.test:{}/start", outer.port));
    assert_eq!((x.code, x.status), ("address_not_allowed", 403));
    let x = err(&e, &format!("http://pub.test:{}/meta", outer.port));
    assert_eq!((x.code, x.status), ("address_not_allowed", 403));
    assert_eq!(inner.conns(), 0, "the loopback target was never contacted");
    assert_eq!(outer.conns(), 2);
}

#[test]
fn b6_dns_rebinding_uses_the_pinned_answer_and_refuses_the_next_hop() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let up = Fake::start(|head| {
        if head.starts_with("GET /start") {
            http("302 Found", &[("Location", "/next")], b"")
        } else {
            page("<title>rebound</title>")
        }
    });
    let _ports = test_ports::allow(&[up.port]);
    // First answer: "public" (our fake); the name then flips to loopback.
    let _p = test_dns::pin("flip.test", vec![test_dns::public(LOOP), test_dns::plain(LOOP)]);
    let x = err(&e, &format!("http://flip.test:{}/start", up.port));
    assert_eq!((x.code, x.status), ("address_not_allowed", 403));
    assert_eq!(up.conns(), 1, "only the pinned first hop connected; the rebound hop never did");
}

fn chain(last_redirects: bool) -> Fake {
    Fake::start(move |head| {
        let n: usize = head.strip_prefix("GET /r").and_then(|r| r.split(' ').next()).and_then(|d| d.parse().ok()).unwrap_or(99);
        if n < 3 || (n == 3 && last_redirects) {
            http("302 Found", &[("Location", &format!("/r{}", n + 1))], b"")
        } else {
            page("<title>end of chain</title>")
        }
    })
}

#[test]
fn b7_three_redirects_pass_and_a_fourth_is_refused() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let ok = chain(false);
    let over = chain(true);
    let _ports = test_ports::allow(&[ok.port, over.port]);
    let _p = test_dns::pin("hops.test", vec![test_dns::public(LOOP)]);
    let f = e.fetch(&format!("http://hops.test:{}/r0", ok.port)).expect("3 redirects");
    assert_eq!(f.preview.title.as_deref(), Some("end of chain"));
    let x = err(&e, &format!("http://hops.test:{}/r0", over.port));
    assert_eq!((x.code, x.status, x.reason.as_deref()), ("no_preview", 422, Some("too_many_redirects")));
    assert_eq!(over.conns(), 4, "the 4th redirect isn't followed");
}

#[test]
fn https_to_http_redirect_is_refused() {
    let _a = AirgapEnv::set(false);
    let ca = crate::egress::test_util::ca();
    let (cert, key) = crate::egress::test_util::leaf(&ca, &["tls.test"]);
    let plain = Fake::start(|_| page("<title>downgraded</title>"));
    let resp: &'static [u8] = Box::leak(
        format!("HTTP/1.1 302 Found\r\nLocation: http://plain.test:{}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", plain.port)
            .into_bytes()
            .into_boxed_slice(),
    );
    let (tls_port, _rx) = crate::egress::test_util::serve(cert, key, resp);
    let _roots = crate::egress::test_util::Roots::set(crate::egress::test_util::root(&ca));
    let _ports = test_ports::allow(&[tls_port, plain.port]);
    let _p1 = test_dns::pin("tls.test", vec![test_dns::public(LOOP)]);
    let _p2 = test_dns::pin("plain.test", vec![test_dns::public(LOOP)]);
    let (e, _) = engine();
    let x = err(&e, &format!("https://tls.test:{tls_port}/"));
    assert_eq!((x.code, x.reason.as_deref()), ("no_preview", Some("insecure_redirect")));
    assert_eq!(plain.conns(), 0);
}

// ── B8: scheme, port, user info; one-time links ──────────────────────

#[test]
fn b8_bad_schemes_ports_and_user_info_never_connect() {
    let _a = AirgapEnv::set(false);
    let (e, dns) = engine();
    let f = Fake::start(|_| page("<title>never</title>"));
    let before = test_dns::lookups();
    for (u, code) in [
        (format!("http://127.0.0.1:{}/", f.port), "port_not_allowed"),
        ("http://example.com:8080/".to_string(), "port_not_allowed"),
        ("https://example.com:22/".to_string(), "port_not_allowed"),
        ("ftp://example.com/x".to_string(), "bad_url"),
        ("file:///etc/passwd".to_string(), "bad_url"),
        ("data:text/html,<title>x</title>".to_string(), "bad_url"),
        ("javascript:alert(1)".to_string(), "bad_url"),
        ("https://user:pw@example.com/".to_string(), "bad_url"),
        (format!("https://example.com/{}", "a".repeat(2100)), "bad_url"),
    ] {
        let x = err(&e, &u);
        assert_eq!((x.code, x.status), (code, 400), "{u}");
    }
    // The default port written out is the default port.
    let _p = test_dns::pin("dflt.test", vec![test_dns::plain("10.0.0.9".parse().unwrap())]);
    assert_eq!(err(&e, "https://dflt.test:443/").code, "address_not_allowed", "explicit :443 is allowed past rule 1");
    assert_eq!(f.conns(), 0);
    assert_eq!(test_dns::lookups(), before + 1, "only the :443 case looked anything up");
    assert_eq!(dns.load(Ordering::SeqCst), 0);
}

#[test]
fn one_time_links_are_never_opened() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let f = Fake::start(|_| page("<title>used up</title>"));
    let _ports = test_ports::allow(&[f.port]);
    let _p = test_dns::pin("once.test", vec![test_dns::public(LOOP)]);
    let before = test_dns::lookups();
    for path in ["/reset/abc", "/?token=1", "/verify", "/x?X-Amz-Signature=ab", "/s/aB3dE5gH7jK9mN1pQ3rS5"] {
        let x = err(&e, &format!("http://once.test:{}{path}", f.port));
        assert_eq!((x.code, x.reason.as_deref()), ("no_preview", Some("sensitive_link")), "{path}");
    }
    assert_eq!(f.conns(), 0);
    assert_eq!(test_dns::lookups(), before, "refused before any lookup");
}

/// M1: a short or click-tracking link that redirects to a reset page is
/// stopped at the redirect (the reset page is never contacted), and a
/// token in a query VALUE is never opened at all.
#[test]
fn a_redirect_to_a_one_time_link_is_never_followed() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let reset = Fake::start(|_| page("<title>Password reset done</title>"));
    let target = format!("http://reset.test:{}/reset/abc123", reset.port);
    let short = Fake::start(move |_| http("302 Found", &[("Location", &target)], b""));
    let _ports = test_ports::allow(&[short.port, reset.port]);
    let _p1 = test_dns::pin("short.test", vec![test_dns::public(LOOP)]);
    let _p2 = test_dns::pin("reset.test", vec![test_dns::public(LOOP)]);
    let x = err(&e, &format!("http://short.test:{}/ls/click", short.port));
    assert_eq!((x.code, x.reason.as_deref()), ("no_preview", Some("sensitive_link")));
    assert_eq!(short.conns(), 1);
    assert_eq!(reset.conns(), 0, "the one-time target was never opened");
    // A random-looking query value on the link itself: never opened.
    let x = err(&e, &format!("http://short.test:{}/ls/click?upn=aB3dE5gH7jK9mN1pQ3rS5tU", short.port));
    assert_eq!((x.code, x.reason.as_deref()), ("no_preview", Some("sensitive_link")));
    assert_eq!(short.conns(), 1, "refused before any connect");
}

// ── B9–B11: size, time, DNS ──────────────────────────────────────────

#[test]
fn b9_oversize_html_image_and_gzip_bomb() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    // Head bigger than 1 MiB, with the only title after the cap.
    let mut big = String::from("<html><head><!--");
    big.push_str(&"x".repeat(HTML_CAP + 64 * 1024));
    big.push_str("--><title>After the cap</title></head></html>");
    let big = http("200 OK", &[("Content-Type", "text/html")], big.as_bytes());
    let html = Fake::start(move |_| big.clone());
    // An image link over 5 MiB.
    let huge = http("200 OK", &[("Content-Type", "image/png")], &vec![0u8; IMAGE_CAP + 1024]);
    let img = Fake::start(move |_| huge.clone());
    // A gzip bomb served as text/html despite Accept-Encoding: identity.
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(b"<html><head><!--").expect("gz");
    let zeros = vec![b'a'; 1024 * 1024];
    for _ in 0..20 {
        gz.write_all(&zeros).expect("gz");
    }
    let gz = gz.finish().expect("gz");
    assert!(gz.len() < 200 * 1024, "the bomb is small on the wire: {}", gz.len());
    let bomb = http("200 OK", &[("Content-Type", "text/html"), ("Content-Encoding", "gzip")], &gz);
    let bombf = Fake::start(move |_| bomb.clone());
    let _ports = test_ports::allow(&[html.port, img.port, bombf.port]);
    let _p = test_dns::pin("big.test", vec![test_dns::public(LOOP)]);
    for port in [html.port, img.port, bombf.port] {
        let x = err(&e, &format!("http://big.test:{port}/"));
        assert_eq!((x.code, x.status, x.reason.as_deref()), ("no_preview", 422, Some("too_large")), "port {port}");
    }
    // A big page whose head ends early is read only to the head.
    let mut early = String::from("<html><head><title>Early</title></head><body>");
    early.push_str(&"y".repeat(HTML_CAP * 2));
    let early = http("200 OK", &[("Content-Type", "text/html")], early.as_bytes());
    let earlyf = Fake::start(move |_| early.clone());
    let _ports2 = test_ports::allow(&[earlyf.port]);
    let f = e.fetch(&format!("http://big.test:{}/", earlyf.port)).expect("head inside the cap");
    assert_eq!(f.preview.title.as_deref(), Some("Early"));
}

/// A server that drips its answer one byte a second.
fn drip(prefix: &'static [u8], then: &'static [u8]) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().expect("addr").port();
    let conns = Arc::new(AtomicUsize::new(0));
    let c2 = conns.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            c2.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut buf = [0u8; 2048];
                let _ = std::io::Read::read(&mut s, &mut buf);
                if s.write_all(prefix).is_err() {
                    return;
                }
                for b in then {
                    if s.write_all(&[*b]).is_err() {
                        return;
                    }
                    let _ = s.flush();
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        }
    });
    (port, conns)
}

#[test]
fn b10_slow_headers_end_inside_the_page_deadline() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let (port, conns) = drip(b"HTTP/1.1 200 OK\r\n", b"Content-Type: text/html\r\nContent-Length: 10\r\n\r\n<title>x</title>");
    let _ports = test_ports::allow(&[port]);
    let _p = test_dns::pin("slow.test", vec![test_dns::public(LOOP)]);
    let t = Instant::now();
    let x = err(&e, &format!("http://slow.test:{port}/"));
    assert_eq!((x.code, x.status), ("timeout", 504));
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
    assert_eq!(conns.load(Ordering::SeqCst), 1);
}

#[test]
fn b10_slow_body_ends_inside_the_page_deadline() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let (port, _) = drip(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n",
        b"<html><head><meta name=x content=yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy>",
    );
    let _ports = test_ports::allow(&[port]);
    let _p = test_dns::pin("drip.test", vec![test_dns::public(LOOP)]);
    let t = Instant::now();
    let x = err(&e, &format!("http://drip.test:{port}/"));
    assert_eq!((x.code, x.status), ("timeout", 504));
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
}

#[test]
fn b11_hung_dns_times_out_holds_the_slot_and_a_fifth_call_is_busy() {
    let _a = AirgapEnv::set(false);
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let gate_open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let g2 = gate_open.clone();
    let resolver: Resolver = Arc::new(move |_h: &str, _p: u16| {
        if !g2.load(Ordering::SeqCst) {
            let _ = release_rx.lock().expect("rx").recv();
        }
        Err(LookupError::Failed)
    });
    let slots = Slots::new(MAX_SLOTS);
    let e = Arc::new(Engine::new(slots.clone(), resolver, Limits::default()));
    let mut handles = Vec::new();
    for i in 0..MAX_SLOTS {
        let e = e.clone();
        // No AirgapEnv here: this thread's guard already set the process
        // env (and taking a second one would wait on the first).
        handles.push(std::thread::spawn(move || {
            let t = Instant::now();
            let r = e.fetch(&format!("http://hang{i}.test/"));
            (r, t.elapsed())
        }));
    }
    for h in handles {
        let (r, took) = h.join().expect("thread");
        let x = r.expect_err("hung lookup");
        assert_eq!((x.code, x.status), ("timeout", 504));
        assert!(took <= Duration::from_millis(2500), "{took:?}");
    }
    assert_eq!(slots.in_use(), MAX_SLOTS, "each stuck lookup still holds its slot");
    let x = err(&e, "http://fifth.test/");
    assert_eq!((x.code, x.status), ("busy", 503));
    // Let the lookups return: the slots come back.
    gate_open.store(true, Ordering::SeqCst);
    for _ in 0..MAX_SLOTS {
        release_tx.send(()).expect("release");
    }
    let until = Instant::now() + Duration::from_secs(5);
    while slots.in_use() > 0 {
        assert!(Instant::now() < until, "slots freed once the lookups returned");
        std::thread::sleep(Duration::from_millis(10));
    }
    let x = err(&e, "http://after.test/");
    assert_eq!((x.code, x.status), ("upstream_error", 502));
}

// ── B12–B15 ──────────────────────────────────────────────────────────

#[test]
fn b12_og_image_private_svg_or_html_posing_as_png_gives_no_image() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let inner = Fake::start(|_| png_resp(&png(64, 64)));
    let ip = inner.port;
    let assets = Fake::start(|head| {
        if head.starts_with("GET /a.svg") {
            http("200 OK", &[("Content-Type", "image/svg+xml")], b"<svg xmlns='http://www.w3.org/2000/svg'><rect width='99' height='99'/></svg>")
        } else {
            http("200 OK", &[("Content-Type", "image/png")], b"<html><body>not a png</body></html>")
        }
    });
    let ap = assets.port;
    let site = Fake::start(move |head| {
        let img = if head.starts_with("GET /private") {
            format!("http://127.0.0.1:{ip}/x.png")
        } else if head.starts_with("GET /meta") {
            "http://169.254.169.254/x.png".to_string()
        } else if head.starts_with("GET /svg") {
            format!("http://assets.test:{ap}/a.svg")
        } else {
            format!("http://assets.test:{ap}/fake.png")
        };
        page(&format!("<title>Has a picture</title><meta property='og:image' content='{img}'>"))
    });
    let _ports = test_ports::allow(&[site.port, inner.port, assets.port]);
    let _p1 = test_dns::pin("site.test", vec![test_dns::public(LOOP)]);
    let _p2 = test_dns::pin("assets.test", vec![test_dns::public(LOOP)]);
    for path in ["/private", "/meta", "/svg", "/fake"] {
        let f = e.fetch(&format!("http://site.test:{}{path}", site.port)).unwrap_or_else(|x| panic!("{path}: {x}"));
        assert_eq!(f.preview.title.as_deref(), Some("Has a picture"), "{path}");
        assert!(f.picture.is_none() && f.preview.image.is_none(), "{path}: no image");
    }
    assert_eq!(inner.conns(), 0, "the private picture was never fetched");
    assert_eq!(assets.conns(), 2);
}

#[test]
fn b13_airgap_refuses_before_any_lookup() {
    let _a = AirgapEnv::set(true);
    let (e, dns) = engine();
    let before = test_dns::lookups();
    let x = err(&e, "https://example.com/story");
    assert_eq!((x.code, x.status), ("airgap", 403));
    assert_eq!(test_dns::lookups(), before);
    assert_eq!(dns.load(Ordering::SeqCst), 0);
}

#[test]
fn b14_no_cookie_authorization_or_referer_ever_sent() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let heads = Arc::new(Mutex::new(Vec::<String>::new()));
    let h2 = heads.clone();
    let up = Fake::start(move |head| {
        h2.lock().expect("heads").push(head.to_string());
        if head.starts_with("GET /start") {
            http("302 Found", &[("Location", "/next"), ("Set-Cookie", "sid=abc; Path=/")], b"")
        } else {
            page("<title>Cookie free</title>")
        }
    });
    let _ports = test_ports::allow(&[up.port]);
    let _p = test_dns::pin("jar.test", vec![test_dns::public(LOOP)]);
    let f = e.fetch(&format!("http://jar.test:{}/start", up.port)).expect("fetch");
    assert_eq!(f.preview.title.as_deref(), Some("Cookie free"));
    let heads = heads.lock().expect("heads").clone();
    assert_eq!(heads.len(), 2);
    for h in &heads {
        let lower = h.to_ascii_lowercase();
        for banned in ["\r\ncookie:", "\r\nauthorization:", "\r\nreferer:"] {
            assert!(!lower.contains(banned), "{banned} sent: {h}");
        }
        assert!(lower.contains("\r\naccept-encoding: identity\r\n"), "{h}");
        assert!(h.contains(" LinkPreview/1\r\n"), "{h}");
        assert!(!lower.contains(&format!("/{}", env!("CARGO_PKG_VERSION"))), "no version in the user agent: {h}");
    }
}

#[test]
fn b15_proxy_env_is_ignored() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let proxy = Fake::start(|_| page("<title>via proxy</title>"));
    let up = Fake::start(|_| page("<title>direct</title>"));
    let p = format!("http://127.0.0.1:{}", proxy.port);
    // Set NO_PROXY first (dropped last), as the vault test does, so a
    // parallel test's loopback client never meets a proxy.
    let _n1 = k2_core::test_env::EnvVar::set("NO_PROXY", "127.0.0.1,localhost,::1");
    let _n2 = k2_core::test_env::EnvVar::set("no_proxy", "127.0.0.1,localhost,::1");
    let _e1 = k2_core::test_env::EnvVar::set("HTTP_PROXY", &p);
    let _e2 = k2_core::test_env::EnvVar::set("HTTPS_PROXY", &p);
    let _e3 = k2_core::test_env::EnvVar::set("ALL_PROXY", &p);
    let _ports = test_ports::allow(&[up.port, proxy.port]);
    let _pin = test_dns::pin("direct.test", vec![test_dns::public(LOOP)]);
    let f = e.fetch(&format!("http://direct.test:{}/", up.port)).expect("direct");
    assert_eq!(f.preview.title.as_deref(), Some("direct"));
    assert_eq!(proxy.conns(), 0);
}

// ── The happy path, parse through fetch, pictures ────────────────────

#[test]
fn a_page_gives_a_clean_preview_and_k2s_own_jpeg() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let pic = smooth_png(1200, 630);
    let assets = Fake::start(move |_| png_resp(&pic));
    let ap = assets.port;
    let site = Fake::start(move |_| {
        page(&format!(
            "<script>document.title='<title>evil</title>'</script>\
             <meta property='og:title' content='The &quot;story&quot;\u{202e} title'>\
             <meta property='og:site_name' content='Example News'>\
             <meta name='description' content='Line one\nline two'>\
             <meta property='og:image' content='http://assets.test:{ap}/card.png'>\
             <link rel='canonical' href='/story'>"
        ))
    });
    let _ports = test_ports::allow(&[site.port, assets.port]);
    let _p1 = test_dns::pin("news.test", vec![test_dns::public(LOOP)]);
    let _p2 = test_dns::pin("assets.test", vec![test_dns::public(LOOP)]);
    let url = format!("http://news.test:{}/story?id=7", site.port);
    let f = e.fetch(&url).expect("preview");
    assert_eq!(f.preview.url, url);
    assert_eq!(f.preview.title.as_deref(), Some("The \"story\" title"));
    assert_eq!(f.preview.site_name.as_deref(), Some("Example News"));
    assert_eq!(f.preview.description.as_deref(), Some("Line one line two"));
    assert_eq!(f.preview.canonical_url.as_deref(), Some(format!("http://news.test:{}/story", site.port).as_str()));
    let pic = f.picture.expect("picture");
    assert!(pic.jpeg.starts_with(&[0xFF, 0xD8, 0xFF]), "always JPEG");
    assert!(pic.jpeg.len() <= 64 * 1024);
    assert_eq!((pic.width, pic.height), (600, 315));
    assert_eq!(pic.reference, lp::ref_for(&pic.jpeg));
    let img = f.preview.image.expect("image field");
    assert_eq!((img.reference.as_str(), img.width, img.height, img.mime.as_str()), (pic.reference.as_str(), 600, 315, "image/jpeg"));
}

#[test]
fn an_image_link_gives_an_image_only_preview_and_other_types_none() {
    let _a = AirgapEnv::set(false);
    let (e, _) = engine();
    let pic = smooth_png(300, 200);
    let up = Fake::start(move |head| {
        if head.starts_with("GET /pic") {
            png_resp(&pic)
        } else if head.starts_with("GET /empty") {
            page("<meta property='og:site_name' content='Only a site'>")
        } else if head.starts_with("GET /404") {
            http("404 Not Found", &[("Content-Type", "text/html")], b"<title>nope</title>")
        } else {
            http("200 OK", &[("Content-Type", "application/pdf")], b"%PDF-1.4")
        }
    });
    let _ports = test_ports::allow(&[up.port]);
    let _p = test_dns::pin("files.test", vec![test_dns::public(LOOP)]);
    let f = e.fetch(&format!("http://files.test:{}/pic.png", up.port)).expect("image link");
    assert_eq!(f.preview.title, None);
    assert_eq!(f.picture.as_ref().map(|p| (p.width, p.height)), Some((300, 200)));
    let x = err(&e, &format!("http://files.test:{}/doc.pdf", up.port));
    assert_eq!((x.code, x.reason.as_deref()), ("no_preview", Some("not_a_page")));
    let x = err(&e, &format!("http://files.test:{}/empty", up.port));
    assert_eq!((x.code, x.reason.as_deref()), ("no_preview", Some("no_metadata")));
    let x = err(&e, &format!("http://files.test:{}/404", up.port));
    assert_eq!((x.code, x.reason.as_deref()), ("no_preview", Some("http_404")));
}

#[test]
fn pictures_are_jpeg_small_exif_free_and_tracking_pixels_are_dropped() {
    // A big source: shrunk to 600 on the longer side.
    let p = picture_from(&smooth_png(2400, 1200)).expect("big");
    assert_eq!((p.width, p.height), (600, 300));
    assert!(p.jpeg.len() <= 64 * 1024, "{}", p.jpeg.len());
    // Noise (hard to compress) still ends at most 600 px and 64 KiB.
    let p = picture_from(&png(2400, 1200)).expect("noisy");
    assert!(p.width.max(p.height) <= 600);
    assert!(p.jpeg.len() <= 64 * 1024, "{}", p.jpeg.len());
    // A JPEG carrying an EXIF block comes out without one.
    let mut src = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(80, 60, image::Rgb([10, 200, 30])))
        .write_to(&mut src, image::ImageFormat::Jpeg)
        .expect("jpeg");
    let src = src.into_inner();
    let tiff: &[u8] = b"MM\x00\x2a\x00\x00\x00\x08\x00\x00\x00\x00\x00\x00";
    let mut app1 = b"Exif\x00\x00".to_vec();
    app1.extend_from_slice(tiff);
    let mut with_exif = vec![0xFF, 0xD8, 0xFF, 0xE1];
    with_exif.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    with_exif.extend_from_slice(&app1);
    with_exif.extend_from_slice(&src[2..]);
    assert!(with_exif.windows(4).any(|w| w == b"Exif"));
    let p = picture_from(&with_exif).expect("exif jpeg");
    assert!(!p.jpeg.windows(4).any(|w| w == b"Exif"), "EXIF gone");
    assert_eq!((p.width, p.height), (80, 60));
    // Tracking pixels.
    assert!(picture_from(&png(1, 1)).is_none());
    assert!(picture_from(&png(31, 400)).is_none());
    assert!(picture_from(&png(32, 32)).is_some());
    // SVG and HTML are never pictures.
    assert!(picture_from(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_none());
    assert!(picture_from(b"<html></html>").is_none());
}

#[test]
fn a_decompression_bomb_png_is_refused_by_the_limits() {
    // A real 64×64 PNG whose header then claims 100000×100000.
    let mut b = png(64, 64);
    // IHDR data starts at 16 (8 signature + 4 length + 4 type).
    b[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    b[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&b[12..29]);
    b[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    assert!(picture_from(&b).is_none());
}

#[test]
fn errors_map_to_the_route_codes() {
    let e = FetchError::from(EgressError { code: "address_not_allowed", status: 403, hint: "x.test points at a private or local address; only an exact IP site can reach those".into() });
    assert_eq!((e.code, e.status), ("address_not_allowed", 403));
    assert_eq!(e.hint, "x.test is a private or local address; links there get no preview", "our own wording, not the vault's");
    assert_eq!(FetchError::from(EgressError { code: "upstream_error", status: 504, hint: "h".into() }).code, "timeout");
    assert_eq!(FetchError::from(EgressError { code: "timeout", status: 504, hint: "h".into() }).status, 504);
    assert_eq!(FetchError::from(EgressError { code: "upstream_error", status: 502, hint: "h".into() }).status, 502);
    assert_eq!(FetchError::from(EgressError { code: "airgap", status: 403, hint: "h".into() }).code, "airgap");
    assert!(user_agent().ends_with(" LinkPreview/1"));
    assert!(!user_agent().contains(env!("CARGO_PKG_VERSION")));
}
