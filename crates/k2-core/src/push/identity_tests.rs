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
