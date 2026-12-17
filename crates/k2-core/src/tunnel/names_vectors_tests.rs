//! K2 Web's names block, as the control plane's shared names vectors say
//! it: a byte-identical copy of the canonical file, run through this
//! daemon's parser. A change to the copy comes from the canonical file only:
//! the control plane's names vectors, copied whole when K2 Web sends a new
//! sha, in one change with [`VECTORS_SHA256`]. No label is added here by
//! hand.

use super::*;
use sha2::{Digest, Sha256};

/// The copy, kept with the brand crate (crates/k2-brand/data), whose build
/// reads its reserved labels: one file for the parser and the label rules.
const VECTORS: &[u8] = include_bytes!("../../../k2-brand/data/names-vectors.json");

/// SHA-256 of the copy, pinned so an edit here shows up as a failure.
const VECTORS_SHA256: &str = "19698944a3a89e96986bb535c089551345638ed68a66030a9fb7d04a33cfb649";

/// Where the daemon would be stricter than the control plane: a case whose
/// names are not hostnames, which the daemon never takes (the answer is
/// Malformed and the box keeps its last good names). None today: the
/// control plane refuses such labels itself (the `refused-*` cases), and
/// the daemon's own check stays as the belt.
const DAEMON_IS_STRICTER: &[&str] = &[];

/// The `reservedChecks` entries the pinned copy holds (the copy and this
/// count move together with [`VECTORS_SHA256`]).
const RESERVED_CHECKS: usize = 15;

#[test]
fn the_vectors_are_the_pinned_copy() {
    assert_eq!(format!("{:x}", Sha256::digest(VECTORS)), VECTORS_SHA256);
}

/// Every shared reserved label, and every `reservedChecks` entry (a label
/// and whether the control plane reserves it), gives the same answer
/// through the one rule every check here uses, [`crate::brand::label_is_reserved`].
#[test]
fn the_reserved_labels_and_checks_answer_as_the_control_plane() {
    let doc: Value = serde_json::from_slice(VECTORS).expect("the vectors are JSON");
    let labels = doc["reservedLabels"].as_array().expect("a reservedLabels list");
    assert!(!labels.is_empty());
    for l in labels {
        let l = l.as_str().expect("a label");
        assert!(crate::brand::label_is_reserved(l), "reservedLabels {l:?}");
    }
    let checks: &[serde_json::Value] = doc.get("reservedChecks").map(|v| v.as_array().expect("reservedChecks is a list").as_slice()).unwrap_or(&[]);
    assert_eq!(checks.len(), RESERVED_CHECKS, "the reservedChecks entries");
    for c in checks {
        let label = c["label"].as_str().expect("a label");
        let want = c["reserved"].as_bool().expect("reserved is true or false");
        assert_eq!(crate::brand::label_is_reserved(label), want, "reservedChecks {label:?}");
    }
}

fn version_of(expect: &Value, name: &str) -> u64 {
    expect["namesVersion"]
        .as_u64()
        .unwrap_or_else(|| panic!("{name}: namesVersion is not an integer"))
}

/// The entries K2 Web means: the features that are true, sorted.
fn entries_of(expect: &Value, name: &str) -> Vec<NameEntry> {
    let list = expect["names"].as_array().unwrap_or_else(|| panic!("{name}: no names list"));
    list.iter()
        .map(|e| {
            let text = |k: &str| e[k].as_str().unwrap_or_else(|| panic!("{name}: no {k}")).to_string();
            let mut features: Vec<String> = e["features"]
                .as_object()
                .unwrap_or_else(|| panic!("{name}: features is not an object"))
                .iter()
                .filter(|(_, on)| on.as_bool().unwrap_or_else(|| panic!("{name}: a feature that is not a bool")))
                .map(|(w, _)| w.clone())
                .collect();
            features.sort();
            NameEntry {
                zone: text("zone"),
                fqdn: text("fqdn"),
                features,
                turn: e.get("turn").and_then(Value::as_str).map(str::to_string),
            }
        })
        .collect()
}

#[test]
fn every_vector_parses_as_k2_web_means_it() {
    let doc: Value = serde_json::from_slice(VECTORS).expect("the vectors are JSON");
    let cases = doc["cases"].as_array().expect("a cases list");
    assert_eq!(cases.len(), 65, "the 65 shared cases");
    let (mut active, mut revoked, mut absent) = (0, 0, 0);
    let mut stricter = Vec::new();
    for c in cases {
        let name = c["name"].as_str().expect("a case name");
        let expect = &c["expect"];
        let wire: WireNames = serde_json::from_value(expect.clone())
            .unwrap_or_else(|e| panic!("{name}: the names fields: {e}"));
        let got = parse_for(&wire, None);
        if DAEMON_IS_STRICTER.contains(&name) {
            assert!(matches!(got, NamesAnswer::Malformed(_)), "{name}: the daemon refuses it, got {got:?}");
            stricter.push(name);
            continue;
        }
        match expect.get("namesStatus").and_then(Value::as_str) {
            None => {
                assert_eq!(got, NamesAnswer::Absent, "{name}");
                if TENANT_ZONE.is_some() {
                    assert_eq!(parse(&wire), NamesAnswer::Absent, "{name}: tenant parse");
                }
                absent += 1;
            }
            Some("none") => {
                let want = NamesAnswer::Usable {
                    names: BoxNames::Revoked { version: version_of(expect, name) },
                    dropped: Vec::new(),
                };
                assert_eq!(got, want, "{name}");
                if TENANT_ZONE.is_some() {
                    assert_eq!(parse(&wire), want, "{name}: tenant parse");
                }
                revoked += 1;
            }
            Some("ok") => {
                let NamesAnswer::Usable { names: BoxNames::Active(n), dropped } = got else {
                    panic!("{name}: expected an active list, got {got:?}");
                };
                assert!(dropped.is_empty(), "{name}: dropped {dropped:?}");
                assert_eq!(n.version, version_of(expect, name), "{name}");
                assert_eq!(Some(n.primary_zone.as_str()), expect["primaryZone"].as_str(), "{name}");
                assert_eq!(n.entries, entries_of(expect, name), "{name}");
                if let Some(own) = TENANT_ZONE {
                    if n.entries.iter().any(|e| e.zone != own) {
                        assert!(
                            matches!(parse(&wire), NamesAnswer::Malformed(ref why) if why.contains("is not this brand's zone")),
                            "{name}: partner build must refuse foreign-zone vector"
                        );
                    } else {
                        assert_eq!(
                            parse(&wire),
                            NamesAnswer::Usable { names: BoxNames::Active(n), dropped },
                            "{name}: partner build must accept its own tenant-zone vector"
                        );
                    }
                }
                active += 1;
            }
            Some(other) => panic!("{name}: unknown namesStatus {other:?}"),
        }
    }
    assert_eq!(stricter, DAEMON_IS_STRICTER, "every stricter case is in the vectors, in order");
    assert_eq!((active, revoked, absent), (34, 25, 6), "the cases by outcome");
}
