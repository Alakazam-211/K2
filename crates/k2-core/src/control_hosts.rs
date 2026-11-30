//! The control endpoints as lists: the k2 host first, its k5 twin next.
//!
//! Each kind of control endpoint (K2 Connect, the cert broker, the push
//! gateway, the default relay) has one compiled-in host
//! (`hosts::CONNECT_BASE` and the others) and, for our brands, a k5 twin
//! (`hosts::CONNECT_FALLBACKS` and the others) serving the same paths and
//! auth. This module is the one seam for all of them:
//!
//! - [`switch_on`]: the control-host fallback switch, the `settings.json`
//!   key `controlHostFallback`, default off. [`SWITCH_ENV`] overrides it
//!   in debug builds only (tests and dev daemons).
//! - [`in_order`]: the endpoints to try. With the switch off, or with an
//!   endpoint that isn't the compiled-in one (an env or settings
//!   override), it is that endpoint alone: one try, as before.
//! - [`InOrder::send`]: tries them in turn and moves on ONLY when a send
//!   failed to connect (the name didn't resolve, the TCP connect failed,
//!   or the TLS handshake failed). Any HTTP answer, a 4xx or a 5xx too,
//!   is the answer: the twin is the same service, so a refusal there
//!   would be the same refusal. A failure after the connect (a timeout
//!   waiting for the answer, a broken body) is returned too: the request
//!   may have been acted on, so it is never sent twice.
//!
//! Nothing here changes what a token's issuer is: Connect's tokens keep
//! the issuer they have, whichever host handed them out.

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

/// Whether the k5 twins are tried: [`SWITCH_ENV`] (debug builds), else
/// the `controlHostFallback` setting. Off by default.
pub fn switch_on() -> bool {
    env_override(SWITCH_ENV_HONOURED, || std::env::var(SWITCH_ENV).ok())
        .unwrap_or_else(|| crate::app_settings::load().control_host_fallback)
}

/// The endpoints to try for one kind, in order, never empty. `endpoint`
/// is the one in use, `default` the compiled-in one and `fallbacks` its
/// twins. The switch is read only when `endpoint` is the default.
pub fn in_order(endpoint: &str, default: &str, fallbacks: &[&str]) -> InOrder {
    let is_default = endpoint.trim_end_matches('/') == default.trim_end_matches('/');
    let on = is_default && !fallbacks.is_empty() && switch_on();
    InOrder::new(crate::hosts::in_order(endpoint, default, fallbacks, on))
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

    /// `send` to each endpoint in turn until one connects; that send's
    /// result is returned, whatever it is. Only a send that failed to
    /// connect ([`reqwest::Error::is_connect`]: name lookup, TCP connect,
    /// TLS handshake) moves on to the next endpoint; the last endpoint's
    /// result is returned as it is.
    pub fn send<T>(
        &self,
        mut send: impl FnMut(&str) -> Result<T, reqwest::Error>,
    ) -> Result<T, reqwest::Error> {
        self.send_when(|e: &reqwest::Error| e.is_connect(), &mut send)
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
                    crate::log_debug!("[control_hosts] {ep} did not connect; trying the next host");
                }
                other => return other,
            }
        }
        send(last)
    }
}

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

    /// Switch off: the compiled-in endpoint alone, so nothing but the k2
    /// host is ever tried. Switch on: k2 first, then k5. An override is
    /// alone either way.
    #[test]
    fn the_list_is_k2_alone_with_the_switch_off_and_k2_then_k5_with_it_on() {
        use crate::hosts::{CONNECT_BASE, CONNECT_FALLBACKS};
        let _off = crate::test_env::EnvVar::set(SWITCH_ENV, "0");
        assert_eq!(in_order(CONNECT_BASE, CONNECT_BASE, CONNECT_FALLBACKS).all(), ["https://connect.k2.dev"]);
        drop(_off);
        let _on = crate::test_env::EnvVar::set(SWITCH_ENV, "1");
        assert_eq!(
            in_order(CONNECT_BASE, CONNECT_BASE, CONNECT_FALLBACKS).all(),
            ["https://connect.k2.dev", "https://connect.k5.dev"]
        );
        assert_eq!(
            in_order("http://127.0.0.1:9", CONNECT_BASE, CONNECT_FALLBACKS).all(),
            ["http://127.0.0.1:9"],
            "an override is used alone"
        );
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
