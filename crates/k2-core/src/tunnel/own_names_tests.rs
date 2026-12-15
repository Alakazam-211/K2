//! [`OwnNames`] in every brand (`brand_rule_`: k2, k5 and a partner's):
//! a box held on k2.dev, one held on k5.dev, one with no list, and one
//! served in both of our zones.

use super::*;
use crate::tunnel::names::{apply_json_for_test, reset_for_test, ApplyOutcome};
use crate::tunnel::test_support::with_temp_home;

/// Our two zones (k2.dev, k5.dev), from the hosts module.
fn ours() -> [&'static str; 2] {
    [crate::hosts::ZONES[0], crate::hosts::ZONES[1]]
}

fn body(version: u64, primary: &str, fqdns: &[(&str, &str)]) -> String {
    let entries: Vec<String> = fqdns
        .iter()
        .map(|(z, f)| format!(r#"{{"zone":"{z}","fqdn":"{f}","features":{{"e2e":true}}}}"#))
        .collect();
    format!(r#"{{"names":[{}],"primaryZone":"{primary}","namesVersion":{version},"namesStatus":"ok"}}"#, entries.join(","))
}

/// A paired box (`zoe`) with its tunnel.json saved, so the stored list
/// loads for its token.
fn paired() -> crate::tunnel::config::TunnelConfig {
    let cfg = crate::tunnel::config::TunnelConfig {
        token: "k2c_own_names".to_string(),
        subdomain: "zoe".to_string(),
        ..Default::default()
    };
    crate::tunnel::config::save(&cfg).expect("save tunnel.json");
    cfg
}

#[test]
fn names_build_check_and_nest_under_each_zone() {
    let [a, b] = ours();
    let own = OwnNames::in_zones(" Zoe ", &[a, b, a]);
    assert_eq!(own.all(), [format!("zoe.{a}"), format!("zoe.{b}")], "lowercased, trimmed, no repeat");
    assert_eq!(own.primary(), Some(format!("zoe.{a}").as_str()));
    assert_eq!(own.nested("Jobs").as_deref(), Some(format!("jobs.zoe.{a}").as_str()));
    assert_eq!(own.nested_all("jobs"), [format!("jobs.zoe.{a}"), format!("jobs.zoe.{b}")]);
    assert_eq!(own.nested(" "), None);
    for z in [a, b] {
        assert!(own.is_own(&format!("ZOE.{z}.:443")), "{z}: case, dot and port ignored");
        assert_eq!(own.label_under(&format!("jobs.zoe.{z}")).as_deref(), Some("jobs"), "{z}");
        assert_eq!(own.label_under(&format!("a.b.zoe.{z}")).as_deref(), Some("a.b"), "{z}");
        assert_eq!(own.label_under(&format!("zoe.{z}")), None, "{z}: the name itself is no label");
        assert!(own.is_or_under(&format!("jobs.zoe.{z}")));
        assert!(!own.is_or_under(&format!("xzoe.{z}")), "{z}: a dot boundary");
        assert!(!own.is_or_under(&format!("jobs.bob.{z}")), "{z}: another box");
    }
    assert!(!own.is_or_under("jobs.zoe.example.com"));
    let none = OwnNames::in_zones("", &[a]);
    assert!(none.is_empty() && none.primary().is_none() && none.nested("jobs").is_none() && !none.is_or_under(a));
}

#[test]
fn brand_rule_only_zones_the_list_serves_the_label_in_are_added() {
    let [a, b] = ours();
    let both = [format!("zoe.{a}"), format!("zoe.{b}")];
    // No list, or the switch off or in shadow: the primary alone.
    assert_eq!(OwnNames::of_in("zoe", a, Mode::On, None).all(), [format!("zoe.{a}")]);
    for m in [Mode::Off, Mode::Shadow] {
        assert_eq!(OwnNames::of_in("zoe", a, m, Some(&both[..])).all(), [format!("zoe.{a}")], "{m:?}");
    }
    let on = OwnNames::of_in("zoe", b, Mode::On, Some(&both[..]));
    if crate::brand::IS_OURS {
        // Served in both of ours: both, the box's zone first.
        assert_eq!(on.all(), [format!("zoe.{b}"), format!("zoe.{a}")]);
    } else {
        // A partner's box takes no name in our zones, whatever a list says.
        assert_eq!(on.all(), [format!("zoe.{b}")]);
    }
    // Another label in the other zone is not this box's.
    let other = [format!("zoe.{a}"), format!("bob.{b}")];
    assert_eq!(OwnNames::of_in("zoe", a, Mode::On, Some(&other[..])).all(), [format!("zoe.{a}")]);
    // A provider's zone in the list is never built from the label here.
    let partner = [format!("zoe.{a}"), "zoe.partner.example".to_string()];
    assert_eq!(OwnNames::of_in("zoe", a, Mode::On, Some(&partner[..])).all(), [format!("zoe.{a}")]);
}

/// The held list decides: a box held on k2.dev answers `zoe.k2.dev`, one
/// held on k5.dev `zoe.k5.dev`, in either of our brands; with no list, the
/// build's zone. A partner's box keeps its own zone: a list in ours is not
/// for its tenant and is refused.
#[test]
fn brand_rule_a_box_held_on_either_zone_names_itself_there() {
    with_temp_home(|| {
        reset_for_test();
        let cfg = paired();
        assert_eq!(OwnNames::of("zoe").all(), [crate::hosts::box_host("zoe")], "no list: the build's name");
        for (i, z) in ours().into_iter().enumerate() {
            let fqdn = format!("zoe.{z}");
            let outcome = apply_json_for_test(&body(i as u64 + 1, z, &[(z, fqdn.as_str())]), &cfg);
            if crate::brand::IS_OURS {
                assert_eq!(outcome, ApplyOutcome::Replaced, "{z}");
                assert_eq!(OwnNames::of("zoe").all(), std::slice::from_ref(&fqdn), "held on {z}");
                assert_eq!(primary("zoe").as_deref(), Some(fqdn.as_str()));
                assert_eq!(OwnNames::of("zoe").nested("jobs"), Some(format!("jobs.{fqdn}")));
            } else {
                assert_eq!(outcome, ApplyOutcome::Kept, "{z}: not a partner tenant's list");
                assert_eq!(OwnNames::of("zoe").all(), [crate::hosts::box_host("zoe")], "a partner keeps its zone");
            }
        }
        if !crate::brand::IS_OURS {
            let z = crate::hosts::PRIMARY_ZONE;
            let fqdn = format!("zoe.{z}");
            assert_eq!(apply_json_for_test(&body(9, z, &[(z, fqdn.as_str())]), &cfg), ApplyOutcome::Replaced);
            assert_eq!(OwnNames::of("zoe").all(), [fqdn], "its own zone's list");
        }
        reset_for_test();
    });
}

/// The case this module is for, spelled out per brand: a K5 server that
/// kept `<label>.k2.dev`, and a K2 build on a box moved to k5.dev. Both
/// zones are its names when the list holds both. The stored list is read
/// at a daemon start, before any relay refresh.
#[test]
fn brand_rule_a_k5_box_that_kept_its_k2_dev_name_serves_it() {
    with_temp_home(|| {
        reset_for_test();
        let cfg = paired();
        let (kept, other) = match crate::brand::BRAND_ID {
            "k5" => ("k2.dev", "k5.dev"),
            "k2" => ("k5.dev", "k2.dev"),
            _ => {
                reset_for_test();
                return; // a partner: covered above
            }
        };
        let (kept_name, other_name) = (format!("zoe.{kept}"), format!("zoe.{other}"));
        let only = body(1, kept, &[(kept, kept_name.as_str())]);
        assert_eq!(apply_json_for_test(&only, &cfg), ApplyOutcome::Replaced);
        reset_for_test(); // a daemon start: the store on disk only
        assert_eq!(OwnNames::of("zoe").all(), [format!("zoe.{kept}")], "the stored list, from the first ask");
        let both = body(2, kept, &[(kept, kept_name.as_str()), (other, other_name.as_str())]);
        assert_eq!(apply_json_for_test(&both, &cfg), ApplyOutcome::Replaced);
        let own = OwnNames::of("zoe");
        assert_eq!(own.all(), [format!("zoe.{kept}"), format!("zoe.{other}")], "both, the kept zone first");
        assert_eq!(own.label_under(&format!("voice.zoe.{other}")).as_deref(), Some("voice"));
        reset_for_test();
    });
}
