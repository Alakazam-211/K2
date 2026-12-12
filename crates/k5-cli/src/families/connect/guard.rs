//! 0.46.19 (connect-db-guard-v1): the account server check and the
//! daemon's answer, as the shell CLI's `_K2_DB_GUARD_PY`,
//! `_connect_db_guard` and `_connect_db_from_daemon` do them
//! (`cli/src/connect-account.sh`).
//!
//! - [`check`]: `GET <base>/auth/v1/health` the way the shell's Python
//!   urllib asks it (no redirect followed, the person's proxy for an
//!   `https://` server that is not this computer), judged by
//!   [`k2_client::account_db::verdict`], so the binary, the shell and the
//!   daemon refuse with the same words. Only for a base that needs it
//!   ([`k2_client::account_db::guard_applies`]).
//! - [`ask_daemon`]: `GET /cli/tunnel/account-db` from this computer's
//!   daemon, silent: `None` when there is no daemon here to ask (no port or
//!   token, another computer, no answer, an answer that is not one). In an
//!   identity session the passport goes over the cell socket, as the
//!   shell's block sends it.
//!
//! The check catches a base that isn't our account server (a typo, an
//! expired domain, a parked page); it is NOT proof against a hostile
//! server, which can send the same header and body. Authenticity rests on
//! TLS plus the exact allow-list (and the owner for an override).
//!
//! `tests/cli/connect_db_guard.sh` runs the same table against the shell
//! and the binary.

use super::logout::ANON_KEY;
use crate::daemon::Settings;
use crate::families::{get, py_space};
use crate::out::json::{self, Value};
use crate::out::py;
use crate::transport::urllib::{self, Method, Opener, Outcome, Place, Request};
use crate::transport::Auth;
use k2_client::account_db::{self, Failed};
use std::time::Duration;

/// `k2db_check(base, key, ua)`: `Ok` when the base passed, else what
/// failed. `place` and `prefix` are the base's (`login::place`).
pub fn check(place: &Place, prefix: &str, base: &str, ua: &str) -> Result<(), Failed> {
    let req = Request::new(
        Method::Get,
        format!("{prefix}{}", account_db::HEALTH_PATH),
        Duration::from_secs(account_db::CHECK_TIMEOUT_SECS),
    );
    let req = super::logout::with_anon_key(req, ANON_KEY)
    .header("User-Agent", ua)
    .header("Accept", "application/json");
    let (out, mark, location) = urllib::open_url_marked(place, &req);
    match out {
        Outcome::Answer { status, body } => {
            let body = if status == 200 {
                match body {
                    Ok(mut b) => {
                        b.truncate(account_db::MAX_HEALTH_BODY);
                        b
                    }
                    Err(r) => return Err(Failed::Unreachable(r.text())),
                }
            } else {
                Vec::new()
            };
            account_db::verdict(base, status, mark.as_deref(), location.as_deref(), &body)
        }
        Outcome::HttpError { code, .. } => {
            account_db::verdict(base, code, mark.as_deref(), location.as_deref(), b"")
        }
        Outcome::Raised(r) => Err(Failed::Unreachable(r.text())),
    }
}

/// The daemon's sources the shell takes, and how its line says each.
pub fn source_words(source: &str) -> Option<&'static str> {
    match source {
        "env" => Some("from the daemon's K2_CONNECT_DB_URL"),
        "setting" => Some("from the connectDbUrl setting"),
        "served" => Some("served to the daemon by the relay list"),
        _ => None,
    }
}

/// `_connect_db_from_daemon`: `(url, source)` from this computer's daemon,
/// or `None`.
pub fn ask_daemon(s: &Settings) -> Option<(String, String)> {
    if !crate::transport::remote::literal_loopback(&s.host) {
        return None;
    }
    let port = super::login::daemon_port_text(s).and_then(|t| crate::families::curl_port(&t))?;
    let token = match &s.auth {
        Auth::Owner(t) => t.clone(),
        Auth::Passport { passport, .. } => passport.as_str().to_string(),
        Auth::None if s.no_owner_fallback => return None,
        Auth::None => {
            let mut found = None;
            for f in ["heartbeat.token", "daemon.token"] {
                if let Ok(b) = std::fs::read(s.home.join(f)) {
                    let mut b: Vec<u8> = b.into_iter().filter(|c| *c != 0).collect();
                    while b.last() == Some(&b'\n') {
                        b.pop();
                    }
                    let t = String::from_utf8_lossy(&b).into_owned();
                    if !t.is_empty() {
                        found = Some(t);
                    }
                    break;
                }
            }
            found?
        }
    };
    let host = if s.host.contains(':') && !s.host.starts_with('[') {
        format!("[{}]", s.host)
    } else {
        s.host.clone()
    };
    let place = Place {
        host: s.host.trim_matches(['[', ']']).to_string(),
        port,
        netloc: format!("{host}:{port}"),
        tls: false,
        via: None,
    };
    let req = Request::new(Method::Get, "/cli/tunnel/account-db", Duration::from_secs(5))
        .header("Authorization", format!("Bearer {}", token.trim()))
        .header("Accept", "application/json")
        .header("User-Agent", format!("k2-cli/{}", crate::embedded::version()));
    let opener = Opener::from_client(&s.client_on(port, false));
    let sock = opener.session_sock_for(false, &place.netloc, &req);
    let Outcome::Answer { status: 200, body: Ok(body) } = urllib::open_daemon_url(sock, &place, &req) else {
        return None;
    };
    parse_answer(&body)
}

/// The daemon's answer: `url` (one line, no tab) and a `source` the shell
/// knows.
pub fn parse_answer(body: &[u8]) -> Option<(String, String)> {
    let text = std::str::from_utf8(body).ok()?;
    let Ok(Value::Object(pairs)) = json::parse(text) else {
        return None;
    };
    let as_text = |k: &str| match get(&pairs, k) {
        Some(v @ Value::Str(_)) => Some(py::str_of(v)),
        _ => None,
    };
    let url = as_text("url")?;
    let url = url.trim_matches(py_space);
    let source = as_text("source")?;
    if url.is_empty() || url.contains(['\t', '\n']) {
        return None;
    }
    if !matches!(source.as_str(), "env" | "setting" | "served" | "default") {
        return None;
    }
    Some((url.to_string(), source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemon_s_answer() {
        assert_eq!(
            parse_answer(br#"{"url":"https://db.k2.dev","source":"served","kind":"served"}"#),
            Some(("https://db.k2.dev".into(), "served".into()))
        );
        assert_eq!(
            parse_answer(br#"{"url":" https://ttgcalfrzzgkxnfepkiu.supabase.co ","source":"default"}"#),
            Some(("https://ttgcalfrzzgkxnfepkiu.supabase.co".into(), "default".into()))
        );
        for bad in [
            &b""[..],
            b"{}",
            b"[]",
            br#"{"url":"https://db.k2.dev"}"#,
            br#"{"url":"","source":"served"}"#,
            br#"{"url":"https://a\tb","source":"served"}"#,
            br#"{"url":"https://db.k2.dev","source":"elsewhere"}"#,
            br#"{"url":7,"source":"served"}"#,
        ] {
            assert_eq!(parse_answer(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    /// The daemon's question in an identity session: over the cell socket,
    /// marked, nothing on TCP. Outside one (or with `K2_VIA_TCP=1`): over
    /// TCP, unmarked. Bite: `open_url` in place of `open_daemon_url` sends
    /// the passport over TCP.
    #[cfg(unix)]
    #[test]
    fn the_passport_goes_over_the_cell_socket_in_an_identity_session() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::os::unix::net::UnixListener;
        const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 47\r\n\r\n{\"url\":\"https://db.example\",\"source\":\"setting\"}";
        fn serve(mut c: impl Read + Write) -> String {
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut buf).expect("read the request") {
                    0 => break,
                    n => got.extend_from_slice(&buf[..n]),
                }
            }
            c.write_all(ANSWER).expect("answer");
            String::from_utf8(got).expect("a text request")
        }
        for (cgroup, via_tcp, on_socket) in [(true, false, true), (true, true, false), (false, false, false)] {
            let dir = std::path::PathBuf::from(format!("/tmp/k5guard-{}-{cgroup}-{via_tcp}", std::process::id()));
            if dir.exists() {
                std::fs::remove_dir_all(&dir).expect("clear the scratch folder");
            }
            std::fs::create_dir_all(&dir).expect("the scratch folder");
            let sock = dir.join("c.sock");
            let uds = UnixListener::bind(&sock).expect("the cell socket");
            let tcp = TcpListener::bind("127.0.0.1:0").expect("the daemon's port");
            let port = tcp.local_addr().expect("its address").port().to_string();
            let sock_text = sock.to_str().expect("a UTF-8 path").to_string();
            let mut pairs = vec![("K2_PORT", port), ("K2_HOOK_TOKEN", "sess9.pass".into()), ("K2_HOOK_SOCK", sock_text)];
            if cgroup {
                pairs.push(("K2_AGENT_CGROUP", "/a.scope".into()));
            }
            if via_tcp {
                pairs.push(("K2_VIA_TCP", "1".into()));
            }
            let s = crate::daemon::settings(
                |name| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into()),
                &dir,
                &dir,
            );
            // The listener that must not be used answers nothing.
            let served = std::thread::spawn(move || {
                if on_socket {
                    let head = serve(uds.accept().expect("a call on the socket").0);
                    tcp.set_nonblocking(true).expect("nonblocking");
                    assert!(tcp.accept().is_err(), "a TCP connection too");
                    head
                } else {
                    let head = serve(tcp.accept().expect("a call over TCP").0);
                    uds.set_nonblocking(true).expect("nonblocking");
                    assert!(uds.accept().is_err(), "a socket connection too");
                    head
                }
            });
            assert_eq!(ask_daemon(&s), Some(("https://db.example".into(), "setting".into())), "{cgroup} {via_tcp}");
            let head = served.join().expect("the stand-in daemon");
            assert!(head.starts_with("GET /cli/tunnel/account-db HTTP/1.1\r\n"), "{head}");
            assert!(head.contains("\r\nAuthorization: Bearer sess9.pass\r\n"), "{head}");
            assert_eq!(head.contains("\r\nX-K2-Via-Tcp: 1\r\n"), on_socket, "{head}");
            std::fs::remove_dir_all(&dir).expect("remove the scratch folder");
        }
    }

    #[test]
    fn the_source_lines() {
        assert_eq!(source_words("served"), Some("served to the daemon by the relay list"));
        assert_eq!(source_words("setting"), Some("from the connectDbUrl setting"));
        assert_eq!(source_words("env"), Some("from the daemon's K2_CONNECT_DB_URL"));
        assert_eq!(source_words("default"), None);
    }
}
