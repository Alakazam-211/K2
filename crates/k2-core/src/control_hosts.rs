//! The control endpoints as lists: the endpoint first, its twin under our
//! other zone next.
//!
//! Each kind of control endpoint (K2 Connect, the cert broker, the push
//! gateway, the default relay, the relay list, the website's API) has one
//! compiled-in host (`hosts::CONNECT_BASE` and the others, from the brand
//! file's `[control]`: k2.dev in brand k2, k5.dev in brand k5) and, for our
//! brands, a twin under our other zone (`hosts::CONNECT_FALLBACKS` and the
//! others) serving the same paths and auth. This module is the one seam
//! for all of them:
//!
//! - [`switch_on`]: the control-host fallback switch, the `settings.json`
//!   key `controlHostFallback`, default off. [`SWITCH_ENV`] overrides it
//!   in debug builds only (tests and dev daemons). It governs k5.dev
//!   twins only: a k2.dev twin (brand k5's way back during the move) is
//!   tried with no switch until k2.dev's trust ends
//!   (`hosts::K2_DEV_TRUST_ENDS_UNIX`) and never after
//!   (`hosts::twins_to_try`).
//! - [`in_order`]: the endpoints to try. With an endpoint that isn't the
//!   compiled-in one (an env or settings override), it is that endpoint
//!   alone: one try, as before.
//! - [`InOrder::send`]: tries them in turn and moves on ONLY when a send
//!   failed to connect (the name didn't resolve, the TCP connect failed,
//!   or the TLS handshake failed) or was answered with a redirect, which
//!   a machine call never follows ([`refuse_redirects`]: a forwarded
//!   name must never take a bearer, or turn a POST into a GET). Any other
//!   HTTP answer, a 4xx or a 5xx too, is the answer: the twin is the same
//!   service, so a refusal there would be the same refusal. A failure
//!   after the connect (a timeout waiting for the answer, a broken body)
//!   is returned too: the request may have been acted on, so it is never
//!   sent twice.
//!
//! Nothing here changes what a token's issuer is: Connect's tokens keep
//! the issuer they have, whichever host handed them out.

/// The redirect policy of every machine call to a control endpoint: a 3xx
/// is never followed; the send fails with a redirect error
/// ([`reqwest::Error::is_redirect`]), which [`InOrder::send`] treats as a
/// reason to try the twin. So a name that forwards (k2.dev's pages after
/// the move) never receives a bearer the forward would carry on, and a
/// POST is never turned into a GET.
pub fn refuse_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| attempt.error(RedirectRefused))
}

/// The redirect policy of a client that carries a credential to a vendor
/// that isn't ours (the AI vendor's login and usage APIs, Microsoft Graph,
/// Google Calendar): a redirect is followed only to the same scheme, host
/// and port as the request it answers (at most [`SAME_HOST_MAX_HOPS`]),
/// and any other is refused as an error, so a token never leaves the
/// vendor's own host whatever a 3xx says.
pub fn same_host_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let same = attempt.previous().last().is_some_and(|prev| same_origin(prev, attempt.url()));
        if same && attempt.previous().len() <= SAME_HOST_MAX_HOPS {
            attempt.follow()
        } else {
            attempt.error(RedirectRefused)
        }
    })
}

/// How many same-host redirects [`same_host_redirects`] follows.
pub const SAME_HOST_MAX_HOPS: usize = 5;

/// Whether `next` is on the same scheme, host and port as `prev`.
pub fn same_origin(prev: &reqwest::Url, next: &reqwest::Url) -> bool {
    prev.scheme() == next.scheme()
        && prev.host_str().map(str::to_ascii_lowercase) == next.host_str().map(str::to_ascii_lowercase)
        && prev.port_or_known_default() == next.port_or_known_default()
}

/// The error a refused redirect carries.
#[derive(Debug)]
pub struct RedirectRefused;

impl std::fmt::Display for RedirectRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a control endpoint answered a redirect, which is never followed")
    }
}

impl std::error::Error for RedirectRefused {}

/// Whether a send's error means "try the twin": it never connected, or
/// it was answered with a redirect ([`refuse_redirects`]).
pub fn moves_on(e: &reqwest::Error) -> bool {
    e.is_connect() || e.is_redirect()
}

/// Whether an HTTP status is a redirect (for clients that see the 3xx
/// themselves): the same reason to try the twin.
pub fn is_redirect_status(status: u16) -> bool {
    // 304 Not Modified is an answer to a conditional request, never a
    // pointer elsewhere.
    (300..400).contains(&status) && status != 304
}

/// What a control send answered, as far as [`InOrder::send`] needs it: its
/// HTTP status, so a 3xx moves on to the next host.
pub trait Answer {
    /// The answer's HTTP status code.
    fn status_code(&self) -> u16;
}

impl Answer for reqwest::blocking::Response {
    fn status_code(&self) -> u16 {
        self.status().as_u16()
    }
}

/// `(status, body)`: what a send that reads its body at once returns.
impl Answer for (u16, String) {
    fn status_code(&self) -> u16 {
        self.0
    }
}

/// A bare status.
impl Answer for u16 {
    fn status_code(&self) -> u16 {
        *self
    }
}

/// Overrides the switch in debug builds: `1`, `true` or `on` turn it on;
/// `0`, `false` or `off` turn it off (any case, spaces trimmed); anything
/// else leaves it to the setting.
pub const SWITCH_ENV: &str = "K2_CONTROL_FALLBACK";

/// Whether this build reads [`SWITCH_ENV`]: debug builds only. A release
/// daemon takes the switch from `settings.json`.
pub const SWITCH_ENV_HONOURED: bool = cfg!(debug_assertions);

/// A value of [`SWITCH_ENV`]: `None` when it says neither on nor off.
pub fn parse_switch(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" => Some(true),
        "0" | "false" | "off" => Some(false),
        _ => None,
    }
}

fn env_override(honoured: bool, read: impl FnOnce() -> Option<String>) -> Option<bool> {
    if honoured {
        read().as_deref().and_then(parse_switch)
    } else {
        None
    }
}

/// Whether the k5.dev twins are tried: [`SWITCH_ENV`] (debug builds), else
/// the `controlHostFallback` setting. Off by default. (A k2.dev twin does
/// not wait for it: `hosts::twins_to_try`.)
pub fn switch_on() -> bool {
    env_override(SWITCH_ENV_HONOURED, || std::env::var(SWITCH_ENV).ok())
        .unwrap_or_else(|| crate::app_settings::load().control_host_fallback)
}

/// The endpoints to try for one kind, in order, never empty. `endpoint`
/// is the one in use, `default` the compiled-in one and `fallbacks` its
/// twins. The switch is read only when `endpoint` is the default.
pub fn in_order(endpoint: &str, default: &str, fallbacks: &[&str]) -> InOrder {
    let is_default = endpoint.trim_end_matches('/') == default.trim_end_matches('/');
    let on = is_default && fallbacks.iter().any(|f| !crate::hosts::names_k2_dev(f)) && switch_on();
    InOrder::new(crate::hosts::in_order(endpoint, default, fallbacks, on))
}

/// The twins of `fallbacks` to try now, given the switch as read:
/// [`crate::hosts::twins_to_try`] at this computer's clock.
pub fn twins_now<'a>(fallbacks: &[&'a str], switch_on: bool) -> Vec<&'a str> {
    crate::hosts::twins_to_try(fallbacks, switch_on, crate::hosts::unix_now())
}

/// Endpoints tried in order: the first is the one in use, the rest its
/// twins. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InOrder(Vec<String>);

impl InOrder {
    /// `list`, or `[""]` when it is empty (a send to that fails as an
    /// unusable URL, never a silent no-op).
    pub fn new(list: Vec<String>) -> Self {
        if list.is_empty() {
            Self(vec![String::new()])
        } else {
            Self(list)
        }
    }

    /// The endpoint in use (the first).
    pub fn first(&self) -> &str {
        &self.0[0]
    }

    /// All of them, in order.
    pub fn all(&self) -> &[String] {
        &self.0
    }

    /// `send` to each endpoint in turn until one connects and answers
    /// something other than a redirect; that send's result is returned,
    /// whatever it is. A send moves on to the next endpoint when it failed
    /// to connect ([`reqwest::Error::is_connect`]: name lookup, TCP connect,
    /// TLS handshake), when its client refused a redirect
    /// ([`refuse_redirects`], [`reqwest::Error::is_redirect`]), or when it
    /// came back as a 3xx answer the client never treats as a redirect to
    /// follow (a 300, a 304, a 3xx with no `Location`: [`Answer`]) ([`moves_on`],
    /// [`is_redirect_status`]). Nothing is ever sent to a redirect's target.
    /// The last endpoint's result is returned as it is: a 3xx there is the
    /// answer, and every caller reads anything but a 2xx as a failure.
    pub fn send<T: Answer>(
        &self,
        mut send: impl FnMut(&str) -> Result<T, reqwest::Error>,
    ) -> Result<T, reqwest::Error> {
        let (last, before) = self.0.split_last().expect("InOrder is never empty");
        for ep in before {
            match send(ep) {
                Err(e) if moves_on(&e) => {
                    crate::log_debug!("[control_hosts] {ep} did not connect or answered a redirect; trying the next host");
                }
                Ok(a) if is_redirect_status(a.status_code()) => {
                    crate::log_debug!("[control_hosts] {ep} answered {}; never followed, trying the next host", a.status_code());
                }
                other => return other,
            }
        }
        send(last)
    }

    /// [`Self::send`] for any error type: `moves_on` says which errors
    /// were a failure to connect.
    pub fn send_when<T, E>(
        &self,
        moves_on: impl Fn(&E) -> bool,
        mut send: impl FnMut(&str) -> Result<T, E>,
    ) -> Result<T, E> {
        let (last, before) = self.0.split_last().expect("InOrder is never empty");
        for ep in before {
            match send(ep) {
                Err(e) if moves_on(&e) => {
                    crate::log_debug!("[control_hosts] {ep} did not connect or answered a redirect; trying the next host");
                }
                other => return other,
            }
        }
        send(last)
    }
}

#[cfg(test)]
#[path = "control_hosts_redirect_gate_tests.rs"]
mod redirect_gate;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    /// A local HTTP server that answers every request with `status` and
    /// counts the requests it got.
    fn server(status: &'static str) -> (String, Arc<AtomicUsize>) {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", l.local_addr().expect("addr"));
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = [0u8; 4096];
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = s.read(&mut buf);
                h.fetch_add(1, Ordering::SeqCst);
                let body = format!("from {status}");
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, hits)
    }

    /// A loopback URL nothing listens on: a connect there is refused.
    /// The port stays reserved while the returned guard lives, so keep it
    /// until after the send (docs/testing.md rule 8).
    fn closed() -> (crate::test_env::ClosedPort, String) {
        let port = crate::test_env::ClosedPort::new();
        let url = format!("http://127.0.0.1:{}", port.port());
        (port, url)
    }

    fn get(url: &str) -> Result<(u16, String), reqwest::Error> {
        let r = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .build()?
            .get(format!("{url}/x"))
            .send()?;
        let status = r.status().as_u16();
        Ok((status, r.text()?))
    }

    /// [`get`] with the control endpoints' redirect policy.
    fn get_refusing(url: &str) -> Result<(u16, String), reqwest::Error> {
        let r = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .redirect(refuse_redirects())
            .build()?
            .get(format!("{url}/x"))
            .send()?;
        let status = r.status().as_u16();
        Ok((status, r.text()?))
    }

    /// A local HTTP server that answers every request with `status` and a
    /// Location pointing at `to`, counting the requests it got.
    fn redirecting(status: &'static str, to: &str) -> (String, Arc<AtomicUsize>) {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", l.local_addr().expect("addr"));
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let to = to.to_string();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = [0u8; 4096];
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = s.read(&mut buf);
                h.fetch_add(1, Ordering::SeqCst);
                let _ = write!(s, "HTTP/1.1 {status}\r\nLocation: {to}/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        (url, hits)
    }

    #[test]
    fn the_switch_reads_on_and_off_and_nothing_else() {
        for v in ["1", "true", "ON", " on "] {
            assert_eq!(parse_switch(v), Some(true), "{v}");
        }
        for v in ["0", "false", "Off"] {
            assert_eq!(parse_switch(v), Some(false), "{v}");
        }
        for v in ["", "yes", "2"] {
            assert_eq!(parse_switch(v), None, "{v}");
        }
        assert_eq!(env_override(false, || Some("1".into())), None, "a release build never reads the env");
        assert_eq!(env_override(true, || Some("1".into())), Some(true));
        assert_eq!(env_override(true, || None), None);
    }

    /// Off by default: no env, no setting. The setting turns it on, and
    /// the env (debug builds) wins over the setting.
    #[test]
    fn the_switch_is_off_by_default_and_the_setting_turns_it_on() {
        assert!(!crate::app_settings::AppSettings::default().control_host_fallback);
        crate::test_env::with_temp_home(|_| {
            let _e = crate::test_env::EnvVar::remove(SWITCH_ENV);
            assert!(!switch_on(), "no settings file");
            let s = crate::app_settings::AppSettings { control_host_fallback: true, ..Default::default() };
            crate::app_settings::save(&s).expect("save settings");
            assert!(crate::app_settings::load().control_host_fallback, "the key round-trips");
            assert!(switch_on(), "the setting");
            let _off = crate::test_env::EnvVar::set(SWITCH_ENV, "off");
            assert!(!switch_on(), "the env wins in a debug build");
        });
    }

    /// Brand k2 (control on k2.dev): switch off, the compiled-in endpoint
    /// alone; on, k2 then k5. Brand k5 (control on k5.dev): k5 then its
    /// k2.dev twin with the switch off or on, while k2.dev is trusted. An
    /// override is alone either way.
    #[test]
    fn the_list_follows_the_brands_zone_and_the_switch() {
        use crate::hosts::{CONNECT_BASE, CONNECT_FALLBACKS};
        let k5 = crate::brand::BRAND_ID == "k5";
        // A fixed day before k2.dev's trust ends, never today's clock.
        let _clock = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (crate::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string());
        let _off = crate::test_env::EnvVar::set(SWITCH_ENV, "0");
        let off = in_order(CONNECT_BASE, CONNECT_BASE, CONNECT_FALLBACKS);
        drop(_off);
        let _on = crate::test_env::EnvVar::set(SWITCH_ENV, "1");
        let on = in_order(CONNECT_BASE, CONNECT_BASE, CONNECT_FALLBACKS);
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(off.all(), ["https://connect.k2.dev"]);
            assert_eq!(on.all(), ["https://connect.k2.dev", "https://connect.k5.dev"]);
        }
        if k5 {
            assert_eq!(off.all(), ["https://connect.k5.dev", "https://connect.k2.dev"], "no switch for the way back");
            assert_eq!(on.all(), ["https://connect.k5.dev", "https://connect.k2.dev"]);
        }
        assert_eq!(
            in_order("http://127.0.0.1:9", CONNECT_BASE, CONNECT_FALLBACKS).all(),
            ["http://127.0.0.1:9"],
            "an override is used alone"
        );
    }

    /// A refused redirect moves on, as a failed connect does: the first
    /// host answers a 3xx pointing at a third, which is never asked; the
    /// twin answers. Every redirect status.
    #[test]
    fn a_redirect_is_never_followed_and_moves_on() {
        for status in ["301 Moved Permanently", "302 Found", "307 Temporary Redirect", "308 Permanent Redirect"] {
            let (third, third_hits) = server("200 OK");
            let (first, first_hits) = redirecting(status, &third);
            let (second, second_hits) = server("200 OK");
            let list = InOrder::new(vec![first, second.clone()]);
            let mut tried = Vec::new();
            let got = list.send(|ep| {
                tried.push(ep.to_string());
                get_refusing(ep)
            });
            assert_eq!(got.expect("the twin answers"), (200, "from 200 OK".to_string()), "{status}");
            assert_eq!(tried.len(), 2, "{status}");
            assert_eq!(tried[1], second, "{status}");
            assert_eq!(first_hits.load(Ordering::SeqCst), 1, "{status}");
            assert_eq!(second_hits.load(Ordering::SeqCst), 1, "{status}");
            assert_eq!(third_hits.load(Ordering::SeqCst), 0, "{status}: the redirect's target is never asked");
        }
    }

    /// The vendor policy: a redirect to the same host (here the same
    /// loopback server's other path) is followed; one to another host is
    /// refused and its target never asked.
    #[test]
    fn same_host_redirects_follow_only_the_same_origin() {
        let client = |p| reqwest::blocking::Client::builder().timeout(Duration::from_secs(10)).redirect(p).build().unwrap();
        // Another host (another port is another origin): refused.
        let (third, third_hits) = server("200 OK");
        let (first, _) = redirecting("302 Found", &third);
        let e = client(same_host_redirects()).get(format!("{first}/x")).send().expect_err("another host is refused");
        assert!(e.is_redirect(), "{e}");
        assert_eq!(third_hits.load(Ordering::SeqCst), 0, "the other host is never asked");
        // The same origin: followed to the answer.
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", l.local_addr().expect("addr"));
        let to = url.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = [0u8; 4096];
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if req.starts_with("GET /next") {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone");
                } else {
                    let _ = write!(s, "HTTP/1.1 307 Temporary Redirect\r\nLocation: {to}/next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        });
        let r = client(same_host_redirects()).get(format!("{url}/x")).send().expect("the same host is followed");
        assert_eq!((r.status().as_u16(), r.text().unwrap()), (200, "done".to_string()));
        let parse = |u: &str| reqwest::Url::parse(u).unwrap();
        assert!(same_origin(&parse("https://api.example.com/a"), &parse("https://API.example.com:443/b")));
        assert!(!same_origin(&parse("https://api.example.com/a"), &parse("http://api.example.com/a")));
        assert!(!same_origin(&parse("https://api.example.com/a"), &parse("https://evil.example/a")));
        assert!(!same_origin(&parse("https://api.example.com/a"), &parse("https://api.example.com:8443/a")));
    }

    /// A 3xx the client returns as an answer (a 300, a 304, a 302 with no
    /// Location) is not the answer: the twin is asked next. On the last
    /// host it is returned as it is (a failure to every caller); its body
    /// never names a host that gets asked.
    #[test]
    fn a_3xx_answer_that_is_not_followed_moves_on_too() {
        for status in ["300 Multiple Choices", "302 Found", "307 Temporary Redirect"] {
            // `server` answers with no Location header at all.
            let (first, first_hits) = server(status);
            let (second, second_hits) = server("200 OK");
            let list = InOrder::new(vec![first, second]);
            let got = list.send(get_refusing).expect("the twin answers");
            assert_eq!(got.0, 200, "{status}");
            assert_eq!(first_hits.load(Ordering::SeqCst), 1, "{status}");
            assert_eq!(second_hits.load(Ordering::SeqCst), 1, "{status}");
            let (only, _) = server(status);
            let got = InOrder::new(vec![only]).send(get_refusing).expect("the last host's answer");
            assert_eq!(got.0, status[..3].parse::<u16>().unwrap(), "{status}: returned as it is on the last host");
        }
    }

    /// A refused redirect on the last host is returned as the redirect
    /// error, never followed.
    #[test]
    fn a_redirect_on_the_last_host_is_an_error() {
        let (third, third_hits) = server("200 OK");
        let (only, _) = redirecting("301 Moved Permanently", &third);
        let e = InOrder::new(vec![only]).send(get_refusing).expect_err("a redirect is refused");
        assert!(e.is_redirect(), "{e}");
        assert!(moves_on(&e));
        assert_eq!(third_hits.load(Ordering::SeqCst), 0);
        assert!(is_redirect_status(301) && is_redirect_status(308) && !is_redirect_status(200) && !is_redirect_status(404));
        assert!(!is_redirect_status(304), "Not Modified is an answer");
    }

    /// A host that doesn't connect moves on to the next; the next one's
    /// answer is the result.
    #[test]
    fn a_failed_connect_moves_on_to_the_next_host() {
        let (second, hits) = server("200 OK");
        let (_first_port, first) = closed();
        let list = InOrder::new(vec![first, second.clone()]);
        let mut tried = Vec::new();
        let got = list.send(|ep| {
            tried.push(ep.to_string());
            get(ep)
        });
        assert_eq!(got.expect("the second host answers"), (200, "from 200 OK".to_string()));
        assert_eq!(tried.len(), 2);
        assert_eq!(tried[1], second);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    /// An HTTP answer is the answer, a 500 or a 4xx too: the next host is
    /// never sent to.
    #[test]
    fn an_http_error_from_the_first_host_does_not_move_on() {
        for status in ["500 Internal Server Error", "503 Service Unavailable", "404 Not Found", "401 Unauthorized"] {
            let (first, first_hits) = server(status);
            let (second, second_hits) = server("200 OK");
            let list = InOrder::new(vec![first, second]);
            let got = list.send(get).expect("the first host answers");
            assert_eq!(got.1, format!("from {status}"), "{status}");
            assert_eq!(first_hits.load(Ordering::SeqCst), 1, "{status}");
            assert_eq!(second_hits.load(Ordering::SeqCst), 0, "{status}: the twin must not be asked");
        }
    }

    /// The last host's failure is returned as it is.
    #[test]
    fn when_none_connects_the_last_failure_is_returned() {
        let (_first_port, first) = closed();
        let (_second_port, second) = closed();
        let list = InOrder::new(vec![first, second]);
        let mut n = 0;
        let e = list
            .send(|ep| {
                n += 1;
                get(ep)
            })
            .expect_err("nothing listens");
        assert!(e.is_connect(), "{e}");
        assert_eq!(n, 2);
    }

    /// One endpoint (the switch off): one send, its result as it is.
    #[test]
    fn one_endpoint_is_one_send() {
        let mut n = 0;
        let (_only_port, only) = closed();
        let e = InOrder::new(vec![only])
            .send(|ep| {
                n += 1;
                get(ep)
            })
            .expect_err("nothing listens");
        assert!(e.is_connect(), "{e}");
        assert_eq!(n, 1);
        assert_eq!(InOrder::new(Vec::new()).all(), [""], "never empty");
    }
}
