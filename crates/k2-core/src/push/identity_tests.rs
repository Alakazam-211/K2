//! Multi-zone A7: the `X-K2-Subdomain` value of the per-daemon path, as
//! [`GatewayConfig::from_config`] resolves it from `tunnel.json` and the
//! names list, with the switch off, in shadow and on.

use super::*;
use crate::test_env::EnvVar;
use crate::tunnel::config::{self, TunnelConfig};
use crate::tunnel::names;
use crate::tunnel::test_support::with_temp_home;

const PARTNER: &str = r#"{"names":[{"zone":"partner.example","fqdn":"alice.partner.example","features":{"e2e":true}}],"primaryZone":"partner.example","namesVersion":2,"namesStatus":"ok"}"#;

fn resolved() -> GatewayConfig {
    GatewayConfig::from_config().expect("a paired box has the per-daemon path")
}

fn header() -> String {
    let c = resolved();
    let auth = GatewayAuth::Tunnel {
        token: c.tunnel.as_ref().expect("tunnel").0.clone(),
        subdomain: c.tunnel.as_ref().expect("tunnel").1.clone(),
    };
    auth.subdomain_header().expect("the per-daemon path sends it").to_string()
}

#[test]
fn the_header_is_the_label_off_and_the_primary_name_on() {
    with_temp_home(|| {
        let _url = EnvVar::remove(ENV_GATEWAY_URL);
        let _tok = EnvVar::remove(ENV_GATEWAY_TOKEN);
        let _mode = EnvVar::remove(names::MODE_ENV);
        config::save(&TunnelConfig {
            token: "tun-tok".to_string(),
            subdomain: "alice".to_string(),
            ..Default::default()
        })
        .expect("seed tunnel.json");
        names::reset_for_test();
        let cfg = config::load().expect("load");

        // Off (no setting, no list): the bare label, byte for byte as before.
        assert_eq!(header(), "alice");
        assert_eq!(resolved().tunnel, Some(("tun-tok".to_string(), "alice".to_string())));

        // On with no list: the built name.
        {
            let _on = EnvVar::set(names::MODE_ENV, "on");
            assert_eq!(header(), crate::hosts::box_host("alice"));
        }

        // A partner list: on by itself; the list's primary, never the
        // built name. The data.subdomain stamp keeps the label.
        assert_eq!(names::apply_json_for_test(PARTNER, &cfg), names::ApplyOutcome::Replaced);
        assert_eq!(header(), "alice.partner.example");
        assert_ne!(header(), crate::hosts::box_host("alice"));
        assert_eq!(resolved().subdomain, "alice", "the stamp keeps the label");

        // Shadow and off (the test override) send the label.
        {
            let _shadow = EnvVar::set(names::MODE_ENV, "shadow");
            assert_eq!(header(), "alice");
        }
        {
            let _off = EnvVar::set(names::MODE_ENV, "off");
            assert_eq!(header(), "alice");
        }
        names::reset_for_test();
    });
}

/// Answers each call with the next scripted response and records the
/// `X-K2-Subdomain` each call sent.
struct Scripted {
    answers: std::sync::Mutex<Vec<GatewayResponse>>,
    sent: std::sync::Mutex<Vec<String>>,
}

impl Scripted {
    fn new(answers: Vec<GatewayResponse>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self { answers: std::sync::Mutex::new(answers), sent: std::sync::Mutex::new(Vec::new()) })
    }
    fn sent(&self) -> Vec<String> {
        self.sent.lock().expect("sent").clone()
    }
}

impl DispatchSender for Scripted {
    fn post(&self, _url: &str, auth: &GatewayAuth, _body: &serde_json::Value) -> Result<GatewayResponse, PushError> {
        self.sent.lock().expect("sent").push(auth.subdomain_header().expect("the per-daemon path").to_string());
        let mut a = self.answers.lock().expect("answers");
        assert!(!a.is_empty(), "more calls than scripted answers");
        Ok(a.remove(0))
    }
}

fn answer(status: u16, error: &str) -> GatewayResponse {
    GatewayResponse {
        status,
        body: serde_json::json!({ "error": error }).to_string(),
        s0: true,
        s1: false,
        s2: false,
        call_aps: false,
        call_voip: false,
    }
}

fn ok() -> GatewayResponse {
    GatewayResponse { status: 200, body: r#"{"results":[]}"#.into(), s0: true, s1: false, s2: false, call_aps: false, call_voip: false }
}

/// A cloud whose header is `header` (the full name with the switch on and a
/// list held), for the box labelled `alice`.
fn cloud_sending(header: &str, sender: std::sync::Arc<Scripted>) -> K2Cloud {
    K2Cloud::with_config(
        GatewayConfig {
            url: "https://push.example".into(),
            tunnel: Some(("tun-tok".into(), header.into())),
            shared_token: None,
            subdomain: "alice".into(),
        },
        sender,
    )
}

/// Multi-zone A7: a full name refused as `subdomain_zone_not_owned` goes
/// again once with the bare label and asks for a fresh names list, on the
/// per-daemon path and the sealed path. A second refusal is not retried.
#[test]
fn a_zone_refusal_retries_once_with_the_label_and_refreshes() {
    let _relay = super::relay_state_test_lock();
    super::reset_relay_state_for_test();
    let body = serde_json::json!({ "x": 1 });
    let url = "https://push.example/push/dispatch";
    for sealed in [false, true] {
        let send = |cloud: &K2Cloud| {
            let mut out = attempts::RelayOutcome::default();
            if sealed {
                cloud.post_sealed(url, &body, unix_now(), &mut out)
            } else {
                cloud.post_with_fallback(url, &body, &mut out)
            }
        };
        let before = names::zone_refresh_requests();
        let s = Scripted::new(vec![answer(403, names::ZONE_NOT_OWNED), ok()]);
        send(&cloud_sending("alice.partner.example", s.clone())).expect("the label goes through");
        assert_eq!(s.sent(), vec!["alice.partner.example", "alice"], "sealed={sealed}");
        assert_eq!(names::zone_refresh_requests(), before + 1, "one refresh asked (sealed={sealed})");
        super::reset_relay_state_for_test();

        // Refused again with the label: no third call, no loop.
        let before = names::zone_refresh_requests();
        let s = Scripted::new(vec![answer(403, names::ZONE_NOT_OWNED), answer(403, names::ZONE_NOT_OWNED)]);
        assert!(send(&cloud_sending("alice.partner.example", s.clone())).is_err(), "sealed={sealed}");
        assert_eq!(s.sent().len(), 2, "never twice (sealed={sealed})");
        assert_eq!(names::zone_refresh_requests(), before + 1);
        super::reset_relay_state_for_test();
    }
}

/// `subdomain_not_owned` (the token and the label don't match) is never
/// retried with the label; nor is a zone refusal of the bare label itself.
#[test]
fn subdomain_not_owned_and_a_refused_label_are_not_retried() {
    let _relay = super::relay_state_test_lock();
    super::reset_relay_state_for_test();
    let body = serde_json::json!({ "x": 1 });
    let url = "https://push.example/push/dispatch";
    let before = names::zone_refresh_requests();
    let s = Scripted::new(vec![answer(403, "subdomain_not_owned")]);
    let mut out = attempts::RelayOutcome::default();
    assert!(cloud_sending("alice.partner.example", s.clone()).post_with_fallback(url, &body, &mut out).is_err());
    assert_eq!(s.sent(), vec!["alice.partner.example"], "subdomain_not_owned: one call only");
    super::reset_relay_state_for_test();

    let s = Scripted::new(vec![answer(403, names::ZONE_NOT_OWNED)]);
    let mut out = attempts::RelayOutcome::default();
    assert!(cloud_sending("alice", s.clone()).post_with_fallback(url, &body, &mut out).is_err());
    assert_eq!(s.sent(), vec!["alice"], "the label already went out");
    assert_eq!(names::zone_refresh_requests(), before, "no refresh asked");
    super::reset_relay_state_for_test();
}
