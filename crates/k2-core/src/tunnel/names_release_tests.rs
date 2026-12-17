//! Multi-zone A8: acting on `namesStatus: "none"`, end to end through the
//! connector (a stub frpc), with the switch on and off.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::tunnel::config::{self, RelayEndpoint};
use crate::tunnel::connector::{self, TestReachability};
use crate::tunnel::test_support::with_temp_home;
use crate::tunnel::FrpcBinary;

/// A partner zone accepted by `names::parse` in this build: the brand's
/// tenant zone in a partner build, else a fixture partner zone.
fn partner_zone() -> &'static str {
    names::TENANT_ZONE.unwrap_or("partner.example")
}

fn partner_v(version: u64) -> String {
    let z = partner_zone();
    format!(r#"{{"names":[{{"zone":"{z}","fqdn":"alice.{z}","features":{{"e2e":true}}}}],"primaryZone":"{z}","namesVersion":{version},"namesStatus":"ok"}}"#)
}

const PORT: u16 = 57841;
const NONE_V3: &str = r#"{"names":[],"namesVersion":3,"namesStatus":"none"}"#;

fn true_bin() -> PathBuf {
    crate::test_env::true_bin()
}

fn frpc() -> FrpcBinary {
    FrpcBinary::Explicit(true_bin())
}

/// A paired box, auto-start off (the tunnel is started by hand here).
fn seed() -> TunnelConfig {
    config::save(&TunnelConfig {
        relays: vec![RelayEndpoint { host: "10.0.0.1".to_string(), port: 7000 }],
        token: "tok".to_string(),
        subdomain: "alice".to_string(),
        e2e: false,
        ..Default::default()
    })
    .expect("seed tunnel.json");
    super::super::relay_list::reset_state_for_test();
    names::reset_for_test();
    reset_for_test();
    config::load().expect("load")
}

fn hold(body: &str, cfg: &TunnelConfig) {
    assert_eq!(names::apply_json_for_test(body, cfg), names::ApplyOutcome::Replaced, "{body}");
}

/// What the hooks saw: released calls, and each resumed call's `start`.
#[derive(Default)]
struct Seen {
    released: AtomicUsize,
    resumed: Mutex<Vec<bool>>,
}

fn watch_hooks() -> Arc<Seen> {
    let seen = Arc::new(Seen::default());
    let (a, b) = (seen.clone(), seen.clone());
    set_hooks(Hooks {
        released: Box::new(move || {
            a.released.fetch_add(1, Ordering::SeqCst);
        }),
        resumed: Box::new(move |start| b.resumed.lock().expect("seen").push(start)),
    });
    seen
}

/// The files that make the box paired: none of them may move.
fn paired_files() -> (Vec<u8>, String) {
    let json = std::fs::read(config::config_path()).expect("tunnel.json is still there");
    (json, config::load().expect("load").token)
}

/// A partner box running its tunnel gets `none`: the tunnel stops, every
/// start is refused, status says so, the owner's card is raised, and
/// nothing is deleted (no unpair). A later `ok` brings it back.
#[test]
fn none_stops_serving_keeps_the_files_and_a_later_ok_resumes() {
    with_temp_home(|| {
        let _reach = TestReachability::install(|_| true);
        let cfg = seed();
        let seen = watch_hooks();
        hold(&partner_v(2), &cfg);
        assert!(!released(&cfg));
        let st = connector::start(None, PORT, &frpc()).expect("start");
        assert!(st.running);
        assert!(!st.names_released);
        let before = paired_files();

        hold(NONE_V3, &cfg);
        assert!(released(&cfg), "a partner box keeps its switch on after the release");
        assert_eq!(after_refresh(&cfg, false), Step::Released { stopped: true });
        let off = connector::status();
        assert!(!off.running, "a box must not keep serving released names");
        assert!(off.names_released, "status says so");
        assert_eq!(off.names_mode, "on");
        assert_eq!(connector::last_stop_reason().as_deref(), Some(STOP_REASON));
        assert_eq!(seen.released.load(Ordering::SeqCst), 1, "the owner's card");
        let refused = connector::start(None, PORT, &frpc()).expect_err("no start while released");
        assert!(refused.contains("released its names"), "{refused}");
        assert!(!connector::status().running);

        // Never unpaired by itself: tunnel.json, the token, no tombstone.
        assert_eq!(paired_files(), before, "tunnel.json and the token stay");
        let cfg_now = config::load().expect("load");
        assert!(!super::super::unpair::released_state(&cfg_now), "no unpair");
        assert!(super::super::unpair::identity_released(&cfg_now).is_none());
        assert!(cfg_now.enabled, "not disabled either");

        // The next answer while still released: the card again (idempotent
        // on the daemon's side), nothing started.
        assert_eq!(after_refresh(&cfg, true), Step::Released { stopped: false });
        assert_eq!(seen.released.load(Ordering::SeqCst), 2);

        // A later ok: the names are back, the tunnel may start (it was
        // running when they went, so even without auto-start).
        hold(&partner_v(4), &cfg);
        assert!(!released(&cfg));
        assert_eq!(after_refresh(&cfg, true), Step::Resumed { start: true });
        assert_eq!(*seen.resumed.lock().expect("seen"), vec![true]);
        let back = connector::start(None, PORT, &frpc()).expect("starts again");
        assert!(back.running && !back.names_released);
        assert_eq!(back.public_url, Some(format!("https://alice.{}", partner_zone())));
        connector::stop("test").expect("stop");
        reset_for_test();
        names::reset_for_test();
    });
}

/// After a restart while released (the stored state), the box still
/// refuses to start, and a names-back with the tunnel never running and
/// auto-start off asks for no start.
#[test]
fn a_restart_while_released_stays_stopped() {
    with_temp_home(|| {
        let _reach = TestReachability::install(|_| true);
        let cfg = seed();
        let seen = watch_hooks();
        hold(&partner_v(2), &cfg);
        hold(NONE_V3, &cfg);
        names::reset_for_test(); // the daemon restarts
        assert!(released(&cfg), "the store keeps the state and its zone");
        let refused = connector::start(None, PORT, &frpc()).expect_err("no start at boot");
        assert!(refused.contains("released its names"), "{refused}");
        assert!(connector::status().names_released);
        hold(&partner_v(4), &cfg);
        assert_eq!(after_refresh(&cfg, true), Step::Resumed { start: false });
        assert_eq!(*seen.resumed.lock().expect("seen"), vec![false]);
        reset_for_test();
        names::reset_for_test();
    });
}

/// The build's own zone's list (k2.dev in brand k2, k5.dev in brand k5).
fn own_v2() -> String {
    let z = crate::hosts::PRIMARY_ZONE;
    format!(r#"{{"names":[{{"zone":"{z}","fqdn":"alice.{z}","features":{{"e2e":true}}}}],"primaryZone":"{z}","namesVersion":2,"namesStatus":"ok"}}"#)
}

/// Switch off (a box in the build's zone with no setting): `none` is only
/// recorded, byte for byte the old path. The tunnel keeps running and
/// starts, status says nothing is released, no card. A box whose names were
/// in our OTHER zone (a K5 box that kept k2.dev) has its switch on by
/// itself, so its released names are acted on.
#[test]
fn with_the_switch_off_none_is_only_recorded() {
    with_temp_home(|| {
        let _reach = TestReachability::install(|_| true);
        let cfg = seed();
        if !crate::brand::IS_OURS {
            // A partner brand has no platform zone: holding a list in its own
            // zone turns the switch on by itself, so switch-off below uses the
            // test-only env override.
            let _no_env = crate::test_env::EnvVar::remove(names::MODE_ENV);
            hold(&own_v2(), &cfg);
            hold(NONE_V3, &cfg);
            assert_eq!(names::mode_for(&cfg), names::Mode::On, "partner brand: own zone stays on");
            std::fs::remove_file(names::store_path()).expect("remove store");
            names::reset_for_test();
        }
        let _env = if crate::brand::IS_OURS {
            crate::test_env::EnvVar::remove(names::MODE_ENV)
        } else {
            crate::test_env::EnvVar::set(names::MODE_ENV, "off")
        };
        let seen = watch_hooks();
        let own = crate::hosts::box_host("alice");
        hold(&own_v2(), &cfg);
        let st = connector::start(None, PORT, &frpc()).expect("start");
        assert_eq!(st.public_url, Some(format!("https://{own}")));
        hold(NONE_V3, &cfg);
        assert_eq!(names::state(), Some(names::BoxNames::Revoked { version: 3 }), "recorded");
        assert_eq!(names::mode_for(&cfg), names::Mode::Off);
        assert!(!released(&cfg));
        assert_eq!(after_refresh(&cfg, false), Step::Nothing);
        let on = connector::status();
        assert!(on.running, "switch off: nothing stops");
        assert!(!on.names_released);
        assert_eq!(on.public_url, Some(format!("https://{own}")));
        assert_eq!(seen.released.load(Ordering::SeqCst), 0, "no card");
        connector::stop("test").expect("stop");
        connector::start(None, PORT, &frpc()).expect("switch off: starts as before");
        connector::stop("test").expect("stop");

        // Our other zone (a K5 box that kept its k2.dev names, a K2 box
        // moved to k5.dev): its switch is on by itself, revoked too.
        if let Some(other) = crate::hosts::PLATFORM_ZONES.get(1) {
            names::reset_for_test();
            hold(&own_v2().replace(crate::hosts::PRIMARY_ZONE, other), &cfg);
            assert_eq!(names::mode_for(&cfg), names::Mode::On, "{other}: no built name works there");
            hold(NONE_V3, &cfg);
            assert_eq!(names::mode_for(&cfg), names::Mode::On, "{other}: still on once revoked");
            names::reset_for_test();
        }

        // Shadow acts on nothing either.
        let _shadow = crate::test_env::EnvVar::set(names::MODE_ENV, "shadow");
        assert!(!released(&cfg));
        reset_for_test();
        names::reset_for_test();
    });
}

/// A k2.dev box with the switch on acts too: the rule is the switch, not
/// the zone.
#[test]
fn a_k2_dev_box_with_the_switch_on_acts() {
    with_temp_home(|| {
        let _reach = TestReachability::install(|_| true);
        let _env = crate::test_env::EnvVar::set(names::MODE_ENV, "on");
        let cfg = seed();
        let _seen = watch_hooks();
        hold(&own_v2(), &cfg);
        connector::start(None, PORT, &frpc()).expect("start");
        hold(NONE_V3, &cfg);
        assert_eq!(after_refresh(&cfg, false), Step::Released { stopped: true });
        assert!(!connector::status().running);
        reset_for_test();
        names::reset_for_test();
    });
}
