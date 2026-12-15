//! Voice's TURN zone over a fake box and a fake control plane, in every
//! brand (`brand_rule_`: k2, k5 and a partner's, xy): the box asks with its
//! bare label and uses the host the relay returns; a partner box never
//! takes or builds a name under one of our zones; the relay's zone
//! refusals read plainly, in words that name neither our zones nor our
//! product.

use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::*;
use crate::sew::ops::fake::FakeOps;
use crate::sew::ops::CpError;
use crate::sew::secrets::MemSecrets;
use crate::sew::supervisor::{enable_begin, enable_machine, EnableRequest};
use crate::sew::voice::{install_begin, install_machine, preflight, turn_host, InstallRequest};
use k2_core::tunnel::names;

const TARBALL: &str = "/home/k2/sew-0.0.2-x86_64-unknown-linux-gnu.tar.gz";
const MEDIA: &str = "/home/k2/sew-media-0.0.2-x86_64-unknown-linux-gnu.tar.gz";
const PUT: &str = "PUT /turn/dns/lumon";

/// A partner's own label zone: any apex in our brands; in a brand that
/// isn't ours, its own box zone (the only one its names list takes).
fn partner_zone() -> &'static str {
    if k2_core::brand::IS_OURS {
        "partner.example"
    } else {
        k2_core::hosts::PRIMARY_ZONE
    }
}

/// The direct TURN host the fake relay returns under `zone`: a label the
/// daemon could not build from its own (`lumon`), so a box that builds the
/// name instead of using the relay's answer is caught.
fn relay_host(zone: &str) -> String {
    format!("turn-lumon-r.{zone}")
}

fn fixture(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-root-proto/testdata/sew").join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

struct T {
    ops: FakeOps,
    secrets: MemSecrets,
    latch: AtomicBool,
    token: Mutex<Option<String>>,
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
}

/// A box with chat running, its own temp home and no names list held.
fn t() -> T {
    let home = crate::test_support::TempHome::new();
    names::reset_for_test();
    let ops = FakeOps::new();
    ops.files.lock().unwrap().insert(TARBALL.into(), fixture("sew-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
    ops.files.lock().unwrap().insert(MEDIA.into(), fixture("sew-media-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
    let t = T {
        ops,
        secrets: MemSecrets::default(),
        latch: AtomicBool::new(false),
        token: Mutex::new(None),
        _db: k2_core::db::scoped_for_test(),
        _home: home,
    };
    let env = t.env();
    let req = EnableRequest { tarball_path: Some(TARBALL.into()), ..Default::default() };
    let latch = match enable_begin(&env, &req) {
        Ok(Ok(l)) => l,
        Ok(Err(v)) => panic!("no machine: {v}"),
        Err(f) => panic!("{}: {}", f.code, f.hint),
    };
    enable_machine(&env, &req).expect("enable");
    drop(latch);
    t.ops.clear();
    t.ops.cp_calls.lock().unwrap().clear();
    t
}

impl Drop for T {
    fn drop(&mut self) {
        names::reset_for_test();
    }
}

impl T {
    fn env(&self) -> Env<'_> {
        Env { ops: &self.ops, secrets: &self.secrets, latch: &self.latch, token: &self.token }
    }
    fn install(&self) -> Result<Value, Fail> {
        let env = self.env();
        let req = InstallRequest { tarball_path: Some(MEDIA.into()), ..Default::default() };
        let latch = install_begin(&env, &req)?;
        let r = install_machine(&env, &req);
        drop(latch);
        r
    }
    /// Hold a names list whose primary zone is `zone` (with `turn`, the
    /// tunnel name, when given).
    fn hold(&self, zone: &str, turn: Option<&str>, n: u64) {
        let cfg = k2_core::tunnel::config::TunnelConfig { token: format!("tok-zone-{n}"), ..Default::default() };
        let turn = turn.map(|h| format!(r#","turn":"{h}""#)).unwrap_or_default();
        let body = format!(
            r#"{{"names":[{{"zone":"{zone}","fqdn":"lumon.{zone}","features":{{"e2e":true,"voice":true}}{turn}}}],"primaryZone":"{zone}","namesVersion":{n},"namesStatus":"ok"}}"#
        );
        names::apply_json_for_test(&body, &cfg);
        assert_eq!(names::held_primary_zone().as_deref(), Some(zone), "the list is held");
    }
    /// The relay answers `PUT /turn/dns` with `host`.
    fn relay_returns(&self, host: &str) {
        self.ops.queue_cp(
            PUT,
            Ok(json!({"host": host, "ipv4": "203.0.113.7", "ipv6": null, "proxied": false, "ttl": 60,
                "verified_by": {"ipv4": "request_source"}, "changes": {"a": "created", "aaaa": null}})),
        );
    }
    fn cp_body(&self, call: &str) -> Value {
        let calls = self.ops.cp_calls.lock().unwrap();
        calls.iter().rev().find(|(c, _)| c == call).and_then(|(_, b)| b.clone()).unwrap_or_else(|| panic!("no `{call}`"))
    }
    fn stdin_of(&self, argv: &str) -> Value {
        let calls = self.ops.calls.lock().unwrap();
        let c = calls.iter().rev().find(|c| c.argv == argv).unwrap_or_else(|| panic!("no `{argv}` call"));
        serde_json::from_slice(c.stdin.as_ref().expect("stdin")).unwrap()
    }
    /// The one SAN of the last TURN certificate request's CSR, with the
    /// request's keys (sorted).
    fn cert_request(&self) -> (Vec<String>, Vec<String>) {
        let b = self.cp_body("POST /cert");
        let mut keys: Vec<String> = b.as_object().expect("an object").keys().cloned().collect();
        keys.sort();
        (csr_sans(b["csr"].as_str().expect("a CSR")), keys)
    }
    fn turn_zone_row(&self) -> Option<Value> {
        preflight(&self.env()).into_iter().find(|c| c["id"] == "turn_zone")
    }
}

fn csr_sans(csr_pem: &str) -> Vec<String> {
    use x509_parser::extensions::{GeneralName, ParsedExtension};
    use x509_parser::prelude::FromDer;
    let mut reader = csr_pem.as_bytes();
    let (pem, _) = x509_parser::pem::Pem::read(std::io::Cursor::new(&mut reader)).unwrap();
    let (_, csr) = x509_parser::certification_request::X509CertificationRequest::from_der(&pem.contents).unwrap();
    let mut sans = vec![];
    for ext in csr.requested_extensions().into_iter().flatten() {
        if let ParsedExtension::SubjectAlternativeName(san) = ext {
            for n in &san.general_names {
                if let GeneralName::DNSName(d) = n {
                    sans.push(d.to_string());
                }
            }
        }
    }
    sans
}

const CERT_KEYS: [&str; 4] = ["csr", "mode", "subdomain", "token"];

/// The box TURN zone is the held list's primary zone: ours or a partner's.
/// With no list, our build's platform zone in our brands (a k2.dev box
/// asks as before); none in a brand that isn't ours, which alone is
/// refused, with `turn_not_in_zone`, in the preflight too.
#[test]
fn brand_rule_the_turn_zone_is_the_held_primary_zone() {
    let t = t();
    assert_eq!(box_turn_zone().as_deref(), k2_core::hosts::PLATFORM_ZONE, "no list");
    assert_eq!(refusal().is_none(), k2_core::brand::IS_OURS, "only a box with no zone is refused");
    let row = t.turn_zone_row();
    assert_eq!(row.is_some(), !k2_core::brand::IS_OURS, "a fail row only for a box with no zone: {row:?}");
    if let Some(row) = row {
        assert_eq!((row["status"].as_str(), row["detail"].as_str()), (Some("fail"), Some(TURN_NOT_IN_ZONE)));
        let hint = row["hint"].as_str().unwrap();
        assert!(!hint.contains("k2.dev") && !hint.contains("k5.dev"), "{hint}");
    }
    if k2_core::brand::IS_OURS {
        for (i, zone) in k2_core::hosts::PLATFORM_ZONES.iter().enumerate() {
            t.hold(zone, None, 10 + i as u64);
            assert_eq!(box_turn_zone().as_deref(), Some(*zone));
            assert!(refusal().is_none(), "{zone}: our zones both get TURN (the relay serves k5.dev too)");
            assert!(t.turn_zone_row().is_none(), "{zone}");
        }
    }
    t.hold(partner_zone(), None, 20);
    assert_eq!(box_turn_zone().as_deref(), Some(partner_zone()), "never the build's zone for a partner list");
    assert!(refusal().is_none(), "a partner's own zone asks the relay");
    assert_eq!(turn_host("lumon"), None, "a partner's TURN names are the relay's alone");
}

/// A k5.dev box gets TURN with the host the relay returns: the CSR's one
/// SAN, Sew's TURN domain and the recorded host; the request names no zone.
#[test]
fn brand_rule_a_k5_dev_box_gets_turn_with_the_relay_s_host() {
    if !k2_core::brand::IS_OURS {
        // A brand that isn't ours holds no k5.dev list (the names list
        // refuses it): its own case is the partner test below.
        return;
    }
    let t = t();
    t.hold("k5.dev", None, 30);
    t.relay_returns(&relay_host("k5.dev"));
    let v = t.install().expect("voice install on a k5.dev box");
    assert_eq!(t.cp_body(PUT), json!({}), "the bare label; the relay picks the zone");
    let (sans, keys) = t.cert_request();
    assert_eq!(sans, vec![relay_host("k5.dev")], "the CSR's one SAN is the returned host");
    assert_eq!(keys, CERT_KEYS, "no zone in a TURN request");
    assert_eq!(t.stdin_of("engine sew media install")["turn_domain"], relay_host("k5.dev"));
    assert_eq!(voice::load(&t.env()).turn_host.as_deref(), Some(relay_host("k5.dev").as_str()));
    assert_eq!(v["turnHost"], relay_host("k5.dev"), "{v}");
}

/// A partner box with its own zone held gets TURN with the relay's host in
/// that zone, and never builds or takes a k2.dev or k5.dev name: not in the
/// DNS request, the certificate request, Sew's settings or the tunnel name.
#[test]
fn brand_rule_a_partner_box_gets_turn_with_the_relay_s_partner_host() {
    let t = t();
    let zone = partner_zone();
    let tunnel = format!("turn.lumon.{zone}");
    t.hold(zone, Some(&tunnel), 40);
    t.relay_returns(&relay_host(zone));
    t.install().expect("voice install on a partner box");
    let (sans, keys) = t.cert_request();
    assert_eq!(sans, vec![relay_host(zone)], "the CSR's one SAN is the returned host");
    assert_eq!(keys, CERT_KEYS);
    let sew = t.stdin_of("engine sew media install");
    assert_eq!(sew["turn_domain"], relay_host(zone));
    for (call, body) in t.ops.cp_calls.lock().unwrap().iter() {
        let all = format!("{call} {}", body.as_ref().map(Value::to_string).unwrap_or_default());
        assert!(!all.contains("k2.dev") && !all.contains("k5.dev"), "{all}");
    }
    assert!(!sew["turn_domain"].as_str().unwrap().ends_with(".dev"), "{sew}");

    // The tunnel tier: the names list's `turn`, the relay's, and nothing built.
    assert_eq!(k2_core::tunnel::render::voice_turn_host("lumon").as_deref(), Some(tunnel.as_str()));
    assert_eq!(crate::sew::voice_tunnel::host("lumon").as_deref(), Some(tunnel.as_str()));
    *t.ops.confirmed.lock().unwrap() = Some("lumon".into());
    let mut st = voice::load(&t.env());
    crate::sew::voice_tunnel::issue(&t.env(), "lumon", &mut st).expect("a turn-tunnel certificate");
    let b = t.cp_body("POST /cert");
    assert_eq!(b["mode"], crate::sew::voice_tunnel::CERT_MODE);
    assert_eq!(csr_sans(b["csr"].as_str().unwrap()), vec![tunnel.clone()], "the CSR's one SAN is names[].turn");

    // A list that names no tunnel host gets none, never a built one.
    t.hold(zone, None, 41);
    assert_eq!(k2_core::tunnel::render::voice_turn_host("lumon"), None);
    let f = crate::sew::voice_tunnel::host_or_refusal("lumon").expect_err("no tunnel name");
    assert_eq!(f.code, TURN_NOT_ASSIGNED);
}

/// The relay's zone refusals each have their own code and plain words with
/// the relay's code, naming neither our zones nor our product; the last
/// one is the preflight's `warn` row until the relay next answers.
#[test]
fn brand_rule_a_partner_box_the_relay_refuses_reads_plainly() {
    for (relay, ours, status, _) in ZONE_REFUSALS {
        let e = CpError { status: 403, code: relay.into(), detail: "label zone partner.example: see k2.dev docs".into() };
        let f = voice::cp_fail("TURN DNS", &e);
        assert_eq!((f.code, f.status), (ours, status), "{relay}");
        assert!(f.hint.contains(&format!("answered {relay}")), "{}", f.hint);
        for word in ["k2.dev", "k5.dev", "K2", "K5"] {
            assert!(!f.hint.contains(word), "{relay}: {word} in {}", f.hint);
        }
    }

    let t = t();
    let zone = partner_zone();
    t.hold(zone, None, 50);
    t.ops.queue_cp(PUT, Err(CpError { status: 403, code: "zone_voice_off".into(), detail: format!("voice is off for {zone}") }));
    let f = t.install().expect_err("the relay refused");
    assert_eq!(f.code, "turn_zone_voice_off");
    assert!(f.hint.contains("zone_voice_off"), "{}", f.hint);
    assert!(!t.ops.cp_log().contains(&"POST /cert".to_string()), "no certificate after a refusal");
    let row = t.turn_zone_row().expect("the preflight says it");
    assert_eq!((row["status"].as_str(), row["detail"].as_str()), (Some("warn"), Some("turn_zone_voice_off")), "{row}");
    assert!(row["hint"].as_str().unwrap().contains("zone_voice_off"), "{row}");

    // Voice turned on for the zone: the install goes through and the row goes.
    t.relay_returns(&relay_host(zone));
    t.install().expect("voice install once the zone has voice");
    assert!(t.turn_zone_row().is_none(), "the refusal is forgotten");
}

/// A k2.dev box is as before: the bare label to `PUT /turn/dns`, the host
/// it returns (`turn-<label>.k2.dev`) as the CSR's one SAN, the same four
/// request keys, and the same host shown before the relay is asked.
#[test]
fn brand_rule_a_k2_dev_box_is_unchanged() {
    if !k2_core::brand::IS_OURS {
        return;
    }
    let t = t();
    if k2_core::brand::BRAND_ID == "k2" {
        assert_eq!(turn_host("lumon").as_deref(), Some("turn-lumon.k2.dev"), "no list: the build's zone");
    }
    t.hold("k2.dev", None, 60);
    assert_eq!(turn_host("lumon").as_deref(), Some("turn-lumon.k2.dev"));
    t.install().expect("voice install on a k2.dev box"); // the fake relay's own answer
    assert_eq!(t.cp_body(PUT), json!({}));
    let (sans, keys) = t.cert_request();
    assert_eq!(sans, vec!["turn-lumon.k2.dev".to_string()]);
    assert_eq!(keys, CERT_KEYS);
    assert_eq!(t.stdin_of("engine sew media install")["turn_domain"], "turn-lumon.k2.dev");
}

/// The returned host is checked for shape only: one `turn-` label directly
/// under the box TURN zone. A partner box never takes a name under our
/// zones, nor a nested or foreign one.
#[test]
fn brand_rule_the_returned_host_must_sit_in_the_box_s_zone() {
    let _t = t();
    let zone = partner_zone();
    _t.hold(zone, None, 70);
    let ok = |h: &str| returned_direct_host(&json!({"host": h})).map_err(|f| f.code);
    assert_eq!(ok(&relay_host(zone)), Ok(relay_host(zone)));
    assert_eq!(ok(&format!("turn-lumon.{zone}")), Ok(format!("turn-lumon.{zone}")));
    for bad in [
        "turn-lumon.k2.dev".to_string(),
        "turn-lumon.k5.dev".to_string(),
        format!("turn.lumon.{zone}"),
        format!("lumon.{zone}"),
        format!("turn-.{zone}"),
        format!("turn-lumon.x.{zone}"),
        format!("turn-lumon.evil{zone}"),
        String::new(),
    ] {
        assert_eq!(ok(&bad), Err("turn_failed"), "{bad:?}");
    }
}

/// A K5 server that kept `<label>.k2.dev` (blocker 3): voice and server
/// URLs under the zone the box is served in are this box's; the build's
/// zone is not, unless the list serves the box there too. A partner's box
/// keeps its own zone.
#[test]
fn brand_rule_voice_urls_follow_the_zone_the_box_is_served_in() {
    let t = t();
    let ok = |url: &str| crate::sew::voice::check_voice_url(&t.env(), url).map_err(|f| f.code);
    let https = |url: &str| crate::sew::voice::check_https_url(&t.env(), url).map_err(|f| f.code);
    let built = k2_core::hosts::ZONE;
    assert_eq!(ok(&format!("wss://voice.lumon.{built}")).as_deref(), Ok(format!("wss://voice.lumon.{built}").as_str()), "no list");
    let Some(kept) = crate::held_names_tests::other_zone() else {
        return; // a partner: no list in our zones is its
    };
    assert_eq!(ok(&format!("wss://voice.lumon.{kept}")), Err("url_not_on_this_box"), "no list: {kept} is not this box's");
    t.hold(kept, None, 1);
    for url in [format!("wss://voice.lumon.{kept}"), format!("wss://hearth.lumon.{kept}"), format!("wss://lumon.{kept}")] {
        assert_eq!(ok(&url).as_deref(), Ok(url.as_str()), "held on {kept}: {url}");
    }
    assert_eq!(https(&format!("https://lumon.{kept}")).as_deref(), Ok(format!("https://lumon.{kept}").as_str()));
    assert_eq!(ok(&format!("wss://voice.lumon.{built}")), Err("url_not_on_this_box"), "held on {kept} alone");
    assert_eq!(ok(&format!("wss://voice.otherbox.{kept}")), Err("url_not_on_this_box"), "another box");
    assert_eq!(crate::sew::voice::default_voice_url("lumon"), format!("wss://voice.lumon.{kept}"), "the default is accepted");
    let cfg = k2_core::tunnel::config::TunnelConfig { token: "tok-zone-both".to_string(), ..Default::default() };
    let body = format!(
        r#"{{"names":[{{"zone":"{kept}","fqdn":"lumon.{kept}"}},{{"zone":"{built}","fqdn":"lumon.{built}"}}],"primaryZone":"{kept}","namesVersion":9,"namesStatus":"ok"}}"#
    );
    assert_eq!(names::apply_json_for_test(&body, &cfg), names::ApplyOutcome::Replaced);
    for z in [kept, built] {
        let url = format!("wss://voice.lumon.{z}");
        assert_eq!(ok(&url).as_deref(), Ok(url.as_str()), "served in both: {z}");
    }
}
