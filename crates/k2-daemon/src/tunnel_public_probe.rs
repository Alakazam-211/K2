//! The tunnel's end-to-end probe (GitHub #91).
//!
//! frpc was left alone whenever frps still listed its proxy. In the field
//! that was the broken state itself: after a network change (a phone
//! hotspot back to Wi-Fi) frpc's control connection to the relay stayed
//! ESTABLISHED and frps kept the proxy, but nothing sent to the box's public
//! name reached the daemon (curl timed out), so every compute node's
//! heartbeat stopped and all of them read offline until frpc was killed by
//! hand. frpc logged nothing the log watchdog could see.
//!
//! So the daemon fetches its own public `/boot-status` through the relay,
//! every [`k2_core::tunnel::watchdog::E2E_PROBE_EVERY`] while frps lists the proxy
//! ([`connector::probe_url`]). The answer must carry this process's
//! `instanceId`: a relay's error page, another box holding a stale copy of
//! the name, or a timeout is a miss. [`EndToEndProbe`] (pure, in k2-core)
//! turns misses into a restart of frpc ([`connector::restart_unanswered`]),
//! with a backoff so a cause frpc can't fix costs a blip an hour, not a loop.
//!
//! The certificate isn't checked: the `instanceId` is the proof that the
//! answer is ours, and a lapsed certificate is not a dead tunnel. The fetch
//! keeps the person's proxy settings, like the nodes that reach the name.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use k2_core::log_debug;
use k2_core::tunnel::connector;
use k2_core::tunnel::watchdog::{EndToEndProbe, ProbeVerdict};

/// How long one fetch may take (the report's curl gave up at 10 s).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// How often the loop looks at the tunnel (the probe itself runs on its
/// own interval; this only notices registration coming and going).
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// Start the probe loop once per process (a second call does nothing).
pub fn spawn() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("tunnel-public-probe".into()).spawn(|| {
        let mut probe = EndToEndProbe::new();
        loop {
            std::thread::sleep(LOOK_EVERY);
            look(&mut probe, connector::probe_url(), Instant::now(), &|url: &str| answered_as_us(url, crate::boot_status::instance_id()), &|why: &str| {
                connector::restart_unanswered(why)
            });
        }
    });
    if let Err(e) = spawned {
        log_debug!("[tunnel] end-to-end probe: could not start its thread ({e}); the tunnel runs without it");
    }
}

/// One look: `url` is [`connector::probe_url`]'s answer, `fetch` reports
/// whether the public name answered as this daemon, `restart` asks the
/// supervisor for a fresh frpc. Returns the verdict when a probe ran.
pub(crate) fn look(
    probe: &mut EndToEndProbe,
    url: Option<String>,
    now: Instant,
    fetch: &dyn Fn(&str) -> bool,
    restart: &dyn Fn(&str) -> bool,
) -> Option<ProbeVerdict> {
    let Some(url) = url else {
        probe.pause();
        return None;
    };
    if !probe.due(now) {
        return None;
    }
    let verdict = probe.observe(fetch(&url), now);
    match verdict {
        ProbeVerdict::Healthy => {}
        ProbeVerdict::Miss { misses } => {
            log_debug!("[tunnel] end-to-end probe: {url} did not answer as this daemon ({misses} in a row)");
        }
        ProbeVerdict::HeldBack { wait } => {
            log_debug!(
                "[tunnel] end-to-end probe: {url} still silent after a restart; the next restart waits {}s",
                wait.as_secs()
            );
        }
        ProbeVerdict::Restart { restarts } => {
            let why = format!("{url} did not answer as this daemon (restart {restarts} in a row)");
            if !restart(&why) {
                log_debug!("[tunnel] end-to-end probe: the tunnel stopped before the restart");
            }
        }
    }
    Some(verdict)
}

/// Whether `url` answers with this daemon's `instanceId` within
/// [`PROBE_TIMEOUT`]. Any error, status or body without it is `false`.
pub(crate) fn answered_as_us(url: &str, instance_id: &str) -> bool {
    let client = match reqwest::blocking::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .connect_timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .danger_accept_invalid_certs(true)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            log_debug!("[tunnel] end-to-end probe: no HTTP client ({e})");
            return false;
        }
    };
    let Ok(resp) = client.get(url).send() else { return false };
    if !resp.status().is_success() {
        return false;
    }
    let Ok(body) = resp.text() else { return false };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) else { return false };
    v.get("instanceId").and_then(serde_json::Value::as_str) == Some(instance_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::tunnel::watchdog::E2E_PROBE_EVERY;
    use std::cell::Cell;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A one-shot HTTP server on loopback answering `status` + `body`.
    fn serve(status: &'static str, body: String) -> String {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/boot-status", l.local_addr().expect("addr"));
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        url
    }

    #[test]
    fn only_an_answer_with_this_instance_id_counts() {
        assert!(answered_as_us(&serve("200 OK", r#"{"phase":"ready","instanceId":"0123456789abcdef"}"#.into()), "0123456789abcdef"));
        // Another box holding a stale copy of the name.
        assert!(!answered_as_us(&serve("200 OK", r#"{"phase":"ready","instanceId":"fedcba9876543210"}"#.into()), "0123456789abcdef"));
        // A relay's error page, a redirect, a body that isn't ours.
        assert!(!answered_as_us(&serve("502 Bad Gateway", r#"{"instanceId":"0123456789abcdef"}"#.into()), "0123456789abcdef"));
        assert!(!answered_as_us(&serve("302 Found", String::new()), "0123456789abcdef"));
        assert!(!answered_as_us(&serve("200 OK", "<html>not found</html>".into()), "0123456789abcdef"));
        // Nothing listening.
        let closed = {
            let l = TcpListener::bind("127.0.0.1:0").expect("bind");
            format!("http://{}/boot-status", l.local_addr().expect("addr"))
        };
        assert!(!answered_as_us(&closed, "0123456789abcdef"));
    }

    #[test]
    fn a_listener_that_never_answers_is_a_miss_within_the_timeout() {
        // The report's state: the connection is accepted, nothing comes back.
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/boot-status", l.local_addr().expect("addr"));
        let held = std::thread::spawn(move || {
            let conn = l.accept();
            std::thread::sleep(PROBE_TIMEOUT + Duration::from_secs(2));
            drop(conn);
        });
        let t0 = Instant::now();
        assert!(!answered_as_us(&url, "0123456789abcdef"));
        assert!(t0.elapsed() < PROBE_TIMEOUT + Duration::from_secs(2), "gave up at the timeout: {:?}", t0.elapsed());
        held.join().expect("server thread");
    }

    #[test]
    fn two_silent_probes_restart_frpc_and_no_registration_means_no_probe() {
        let mut p = EndToEndProbe::new();
        let fetches = Cell::new(0u32);
        let restarts = Cell::new(0u32);
        let silent = |_: &str| {
            fetches.set(fetches.get() + 1);
            false
        };
        let restart = |why: &str| {
            assert!(why.contains("https://box.example/boot-status"), "{why}");
            restarts.set(restarts.get() + 1);
            true
        };
        let url = || Some("https://box.example/boot-status".to_string());
        let t0 = Instant::now();
        // Not registered: no fetch at all.
        assert_eq!(look(&mut p, None, t0, &silent, &restart), None);
        assert_eq!(fetches.get(), 0);
        // Registered: armed, then one fetch per interval.
        assert_eq!(look(&mut p, url(), t0, &silent, &restart), None, "the first look arms");
        assert_eq!(look(&mut p, url(), t0 + E2E_PROBE_EVERY, &silent, &restart), Some(ProbeVerdict::Miss { misses: 1 }));
        assert_eq!(restarts.get(), 0, "one miss is not a restart");
        assert_eq!(look(&mut p, url(), t0 + E2E_PROBE_EVERY * 2, &silent, &restart), Some(ProbeVerdict::Restart { restarts: 1 }));
        assert_eq!((fetches.get(), restarts.get()), (2, 1));
        // The restart drops registration for a moment: the probe pauses and
        // judges the new frpc only one interval after it registers.
        assert_eq!(look(&mut p, None, t0 + E2E_PROBE_EVERY * 2 + LOOK_EVERY, &silent, &restart), None);
        let back = t0 + E2E_PROBE_EVERY * 2 + LOOK_EVERY * 2;
        assert_eq!(look(&mut p, url(), back, &silent, &restart), None);
        let ours = |_: &str| true;
        assert_eq!(look(&mut p, url(), back + E2E_PROBE_EVERY, &ours, &restart), Some(ProbeVerdict::Healthy));
        assert_eq!(restarts.get(), 1);
    }
}
