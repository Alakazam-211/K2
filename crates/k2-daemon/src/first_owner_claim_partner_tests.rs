//! The partner door ([`admit_partner`]): each step's refusal, in order,
//! with the claim keys, the names and the subdomain given, so these hold
//! in every brand; and the compiled door ([`admit`] for a brand that isn't
//! ours) on this build. Under `K2_BRAND_DIR=brand/xy` they are an xy
//! box's own door.

use super::*;
use k2_core::edge_attest::{claim_key_set, random_nonce, EdgeSigner, BAKED_KEYS};
use k2_core::tunnel::names::{NameEntry, Names};

/// The stand-in partner box zone (brand/xy's) and the box in it.
const ZONE: &str = "box.desk.example.invalid";
const BOX: &str = "zoe.box.desk.example.invalid";
const BODY: &[u8] = br#"{"username":"alice","password":"claimed-pass-123","box":"zoe.box.desk.example.invalid","account":"acct-7"}"#;

fn names(zone: &str, fqdn: &str) -> Names {
    Names {
        version: 1,
        primary_zone: zone.to_string(),
        entries: vec![NameEntry { zone: zone.to_string(), fqdn: fqdn.to_string(), features: vec!["e2e".to_string()], turn: None }],
    }
}

/// A claim signer, the brand's sign-in edge signer, and the door that
/// trusts the first (the claim key set built as the build builds it).
fn setup() -> (EdgeSigner, EdgeSigner, PartnerDoor) {
    let claim = EdgeSigner::generate("xy-claim-unit").expect("key");
    let edge = EdgeSigner::generate("xy-edge-unit").expect("key");
    let (cp, ep) = (claim.public_key_b64(), edge.public_key_b64());
    let keys = claim_key_set(&[(claim.kid(), cp.as_str())], &[(edge.kid(), ep.as_str())], BAKED_KEYS);
    let door = PartnerDoor { keys, names: Some(names(ZONE, BOX)), subdomain: "zoe".to_string() };
    (claim, edge, door)
}

fn sign(s: &EdgeSigner, label: &str, body: &[u8]) -> String {
    s.header("POST", PATH, label, k2_core::edge_attest::now_unix(), &random_nonce(), "-", body)
}

fn try_door(door: &PartnerDoor, header: Option<&str>, body: &[u8]) -> Result<String, String> {
    admit_partner(Ingress::TUNNEL_UPSTREAM, true, Ok(()), door, ZONE, header, PATH, body, k2_core::edge_attest::now_unix()).map(|a| a.kid)
}

/// A claim signed by a claim key, over the box's own name, on the
/// tunnel, with the marker: admitted. Off the tunnel, not a POST, or no
/// marker: refused before anything else is looked at.
#[test]
fn brand_rule_a_partner_claim_is_admitted_only_on_the_tunnel_with_the_marker() {
    assert!(!k2_core::brand::label_is_reserved("zoe"), "the sample label is a name a server can take");
    let (claim, _, door) = setup();
    assert_eq!(try_door(&door, Some(&sign(&claim, "zoe", BODY)), BODY), Ok("xy-claim-unit".to_string()));
    for ingress in [Ingress::Loopback, Ingress::Lan, Ingress::App] {
        let got = admit_partner(ingress, true, Ok(()), &door, ZONE, Some(&sign(&claim, "zoe", BODY)), PATH, BODY, k2_core::edge_attest::now_unix());
        assert_eq!(got.map(|a| a.kid), Err("off_tunnel".to_string()), "{ingress:?}");
    }
    let got = admit_partner(Ingress::TUNNEL_UPSTREAM, false, Ok(()), &door, ZONE, Some(&sign(&claim, "zoe", BODY)), PATH, BODY, k2_core::edge_attest::now_unix());
    assert_eq!(got.map(|a| a.kid), Err("not_post".to_string()));
    for reason in ["no_marker", "marker_owner", "marker_mode"] {
        let got = admit_partner(Ingress::TUNNEL_UPSTREAM, true, Err(reason), &door, ZONE, Some(&sign(&claim, "zoe", BODY)), PATH, BODY, k2_core::edge_attest::now_unix());
        assert_eq!(got.map(|a| a.kid), Err(reason.to_string()));
    }
}

/// No claim keys, no door; no names list, no claim (never a fallback to
/// the subdomain); a list in another zone, a nested name or another label
/// than the tunnel's: refused.
#[test]
fn brand_rule_a_partner_claim_needs_claim_keys_and_the_box_s_own_name() {
    let (claim, _, door) = setup();
    let h = || sign(&claim, "zoe", BODY);
    let no_keys = PartnerDoor { keys: Default::default(), ..setup().2 };
    assert_eq!(try_door(&no_keys, Some(&h()), BODY), Err("no_claim_keys".to_string()));
    let no_names = PartnerDoor { names: None, keys: door.keys.clone(), subdomain: "zoe".into() };
    assert_eq!(try_door(&no_names, Some(&h()), BODY), Err("no_names".to_string()));
    for (zone, fqdn, sub, want) in [
        ("k2.dev", "zoe.k2.dev", "zoe", "wrong_zone"),
        ("box.other.example.invalid", "zoe.box.other.example.invalid", "zoe", "wrong_zone"),
        (ZONE, "x.zoe.box.desk.example.invalid", "zoe", "wrong_label"),
        (ZONE, BOX, "bob", "wrong_label"),
        (ZONE, BOX, "", "wrong_label"),
    ] {
        let d = PartnerDoor { names: Some(names(zone, fqdn)), keys: door.keys.clone(), subdomain: sub.into() };
        assert_eq!(try_door(&d, Some(&h()), BODY), Err(want.to_string()), "{zone} {fqdn} {sub}");
    }
}

/// A box zone at the partner's own domain: a claim for a server's name
/// there (one label, not reserved) is admitted; a names list whose name is
/// a reserved label (its site, its mail, a `_` name, a short or all-digit
/// label, the brand's own extras) is refused (`reserved_label`), signed and
/// bound as the control plane would sign it.
#[test]
fn brand_rule_a_partner_claim_for_a_reserved_label_is_refused() {
    const APEX: &str = "partner.example";
    let (claim, _, door) = setup();
    let try_label = |label: &str| {
        let fqdn = format!("{label}.{APEX}");
        let body = format!(r#"{{"username":"alice","password":"claimed-pass-123","box":"{fqdn}"}}"#);
        let d = PartnerDoor { names: Some(names(APEX, &fqdn)), keys: door.keys.clone(), subdomain: label.into() };
        let h = sign(&claim, label, body.as_bytes());
        admit_partner(Ingress::TUNNEL_UPSTREAM, true, Ok(()), &d, APEX, Some(&h), PATH, body.as_bytes(), k2_core::edge_attest::now_unix()).map(|a| a.kid)
    };
    assert_eq!(try_label("box1"), Ok("xy-claim-unit".to_string()));
    let mut reserved = vec!["www", "mail", "app", "edge", "b1", "42", "turn-box1"];
    reserved.extend(k2_core::hosts::RESERVED_EXTRAS.iter().copied());
    for l in reserved {
        assert_eq!(try_label(l), Err("reserved_label".to_string()), "{l}");
    }
}

/// Only the brand's claim keys sign a claim: the brand's own sign-in edge
/// key, a dashboard kid, any other key, or a claim signed for another
/// label or over another body is refused.
#[test]
fn brand_rule_a_partner_claim_signed_by_the_sign_in_edge_key_is_refused() {
    let (claim, edge, door) = setup();
    assert_eq!(try_door(&door, Some(&sign(&edge, "zoe", BODY)), BODY), Err("bad_attest:unknown_kid".to_string()), "the sign-in edge key");
    let dash = EdgeSigner::generate("k2-edge-dash-2026-09").expect("key");
    assert_eq!(try_door(&door, Some(&sign(&dash, "zoe", BODY)), BODY), Err("bad_attest:unknown_kid".to_string()), "our dashboard's kid");
    assert_eq!(try_door(&door, None, BODY), Err("bad_attest:missing".to_string()));
    assert_eq!(try_door(&door, Some(&sign(&claim, "bob", BODY)), BODY), Err("bad_attest:bad_sig".to_string()), "signed for another label");
    let other = br#"{"username":"mallory","password":"claimed-pass-123","box":"zoe.box.desk.example.invalid"}"#;
    assert_eq!(try_door(&door, Some(&sign(&claim, "zoe", BODY)), other), Err("bad_attest:bad_sig".to_string()), "another body");
    // The same key under a sign-in edge kid is never a claim key either.
    let cp = claim.public_key_b64();
    let as_edge = claim_key_set(&[("xy-claim-unit", cp.as_str())], &[("xy-edge-unit", cp.as_str())], BAKED_KEYS);
    assert!(as_edge.is_empty(), "a claim key that is a sign-in edge key is dropped");
}

/// The zone, signed: the body names the box in full, a JSON string equal
/// byte for byte to the held primary name. Missing, another name, another
/// case, a trailing dot, not a string, `box` twice, or not an object:
/// refused, each signed as the control plane would. An ops login is never
/// made for a partner.
#[test]
fn brand_rule_a_partner_claim_names_its_box_in_full_once() {
    let (claim, _, door) = setup();
    let bodies: [(&[u8], &str); 9] = [
        (&br#"{"username":"alice","password":"claimed-pass-123"}"#[..], "wrong_box"),
        (&br#"{"username":"alice","password":"claimed-pass-123","box":"zoe.k2.dev"}"#[..], "wrong_box"),
        (&br#"{"username":"alice","password":"claimed-pass-123","box":"Acme.box.desk.example.invalid"}"#[..], "wrong_box"),
        (&br#"{"username":"alice","password":"claimed-pass-123","box":"zoe.box.desk.example.invalid."}"#[..], "wrong_box"),
        (&br#"{"username":"alice","password":"claimed-pass-123","box":["zoe.box.desk.example.invalid"]}"#[..], "wrong_box"),
        (&br#"{"username":"alice","password":"claimed-pass-123","box":"zoe.box.desk.example.invalid","box":"zoe.box.desk.example.invalid"}"#[..], "wrong_box"),
        (&br#"{"username":"alice","box":"x.k2.dev","password":"claimed-pass-123","box":"zoe.box.desk.example.invalid"}"#[..], "wrong_box"),
        (&br#"["box","zoe.box.desk.example.invalid"]"#[..], "wrong_box"),
        (&br#"{"username":"alice","password":"claimed-pass-123","box":"zoe.box.desk.example.invalid","opsUsername":"ops"}"#[..], "ops_not_offered"),
    ];
    for (body, want) in bodies {
        assert_eq!(try_door(&door, Some(&sign(&claim, "zoe", body)), body), Err(want.to_string()), "{}", String::from_utf8_lossy(body));
    }
    assert_eq!(object_once(br#"{"a":1,"b":{"a":2}}"#).map(|o| o.len()), Some(2), "a key once at the top is fine");
    assert_eq!(object_once(br#"{"a":1,"a":1}"#), None);
}

/// The zone binding is the signed body's box field while edge headers are
/// v1. When a v2 header that signs the full name is accepted, this fails:
/// the v2 header replaces the box field, and v1 claims stop then.
#[test]
fn brand_rule_the_zone_binding_is_the_box_field_while_headers_are_v1() {
    assert_eq!(ZONE_BINDING, "v1 header + signed body box");
    assert_eq!(BOX_FIELD, "box");
    let claim = EdgeSigner::generate("xy-claim-unit").expect("key");
    let v1 = sign(&claim, "zoe", BODY);
    assert!(v1.starts_with("v1;"), "{v1}");
    let v2 = v1.replacen("v1;", "v2;", 1);
    assert!(k2_core::edge_attest::parse_header(&v2).is_err(), "a v2 header is accepted now: replace the box field and stop v1 claims");
}

/// A partner's claim body (with its box and account) makes the first owner
/// once, as ours does; the account it names (`account`, read on the
/// partner path only) is in the burn record.
#[test]
fn brand_rule_a_partner_claim_makes_the_first_owner_once() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let r = handle_partner(BODY, "edge:xy-claim-unit");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(connect_users::role_for_user("alice"), Some(Role::Owner));
    let rec = connect_users::first_owner_claimed().expect("store").expect("the claim is recorded");
    assert!(rec.contains("user=alice") && rec.contains("account=acct-7"), "{rec}");
    let again = br#"{"username":"bob","password":"claimed-pass-123","box":"zoe.box.desk.example.invalid"}"#;
    assert_eq!(handle_partner(again, "edge:xy-claim-unit").status, "409 Conflict");
    assert!(connect_users::role_for_user("bob").is_none());
}

/// The compiled door for a brand that isn't ours, on this build: ours has
/// no claim keys (the door is shut first); a brand that isn't ours holds
/// its names and takes no dashboard signature, even one this test build
/// trusts through `~/.k2/edge-keys.json` (the claim keys never read it).
#[test]
fn brand_rule_the_compiled_partner_door_takes_no_dashboard_signature() {
    let _home = k2_core::test_env::TempHome::new();
    k2_core::tunnel::names::reset_for_test();
    let label = "zoe";
    let cfg = serde_json::json!({ "token": "tok_claim", "subdomain": label });
    std::fs::write(k2_core::paths::k2_home().join("tunnel.json"), cfg.to_string()).expect("tunnel.json");
    let zone = k2_core::hosts::PRIMARY_ZONE;
    let block = format!(
        r#"{{"names":[{{"zone":"{zone}","fqdn":"{label}.{zone}","features":{{"e2e":true}}}}],"primaryZone":"{zone}","namesVersion":5,"namesStatus":"ok"}}"#
    );
    let tc = k2_core::tunnel::config::TunnelConfig { token: "tok_claim".into(), ..Default::default() };
    assert_eq!(k2_core::tunnel::names::apply_json_for_test(&block, &tc), k2_core::tunnel::names::ApplyOutcome::Replaced);
    let dash = EdgeSigner::generate("k2-edge-dash-unit").expect("key");
    dash.install_trust_file().expect("trust");
    let body = format!(r#"{{"username":"alice","password":"claimed-pass-123","box":"{label}.{zone}"}}"#);
    let h = sign(&dash, label, body.as_bytes());
    let partner = Opener { ours: false, marker: Ok(()) };
    let got = admit(Ingress::TUNNEL_UPSTREAM, true, &partner, Some(&h), PATH, body.as_bytes(), label, k2_core::edge_attest::now_unix());
    let want = if k2_core::brand::IS_OURS { "no_claim_keys" } else { "bad_attest:unknown_kid" };
    assert_eq!(got.map(|a| a.kid), Err(want.to_string()));
    k2_core::tunnel::names::reset_for_test();
}
