//! The shared k1 vectors (`tests/vectors/k1.json`, described in
//! `tests/vectors/README.md`) against this crate's encoder and decoder.
//! A decoder in another language checks itself against the same file.

use kessel_grid::grid_snapshot::{TermGridDelta, TermGridSnapshot};
use kessel_wire::k1::{decode_frame, encode_delta, encode_snapshot, WireFrame};
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/k1.json");

fn vectors() -> Value {
    let v: Value = serde_json::from_str(VECTORS).expect("tests/vectors/k1.json is JSON");
    assert_eq!(v["format"], "k1", "the vectors file is for k1");
    v
}

fn entries<'a>(v: &'a Value, key: &str) -> &'a Vec<Value> {
    let list = v[key]
        .as_array()
        .unwrap_or_else(|| panic!("the vectors file has a \"{key}\" list"));
    assert!(!list.is_empty(), "the \"{key}\" list is empty");
    list
}

fn field<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry[key]
        .as_str()
        .unwrap_or_else(|| panic!("vector {entry}: no string \"{key}\""))
}

fn hex(s: &str) -> Vec<u8> {
    assert!(s.len() % 2 == 0, "odd-length hex: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16).unwrap_or_else(|e| panic!("bad hex {s}: {e}"))
        })
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The kind and JSON object a frame decodes to.
fn decoded(bytes: &[u8]) -> Result<(&'static str, Value), String> {
    match decode_frame(bytes) {
        Ok(WireFrame::Snapshot(s)) => Ok((
            "snapshot",
            serde_json::to_value(&s).expect("snapshot to JSON"),
        )),
        Ok(WireFrame::Delta(d)) => Ok(("delta", serde_json::to_value(&d).expect("delta to JSON"))),
        Err(e) => Err(e.to_string()),
    }
}

#[test]
fn every_frame_decodes_to_its_json() {
    let v = vectors();
    for f in entries(&v, "frames") {
        let name = field(f, "name");
        let (kind, json) =
            decoded(&hex(field(f, "hex"))).unwrap_or_else(|e| panic!("{name}: refused: {e}"));
        assert_eq!(kind, field(f, "kind"), "{name}: kind");
        assert_eq!(
            json, f["json"],
            "{name}: the decoded object differs from the vector's json"
        );
    }
}

#[test]
fn encoding_each_json_gives_its_frame() {
    let v = vectors();
    for f in entries(&v, "frames") {
        let name = field(f, "name");
        let bytes = match field(f, "kind") {
            "snapshot" => {
                let s: TermGridSnapshot = serde_json::from_value(f["json"].clone())
                    .unwrap_or_else(|e| panic!("{name}: json is not a snapshot: {e}"));
                encode_snapshot(&s)
            }
            "delta" => {
                let d: TermGridDelta = serde_json::from_value(f["json"].clone())
                    .unwrap_or_else(|e| panic!("{name}: json is not a delta: {e}"));
                encode_delta(&d)
            }
            other => panic!("{name}: unknown kind {other}"),
        };
        assert_eq!(
            to_hex(&bytes),
            field(f, "hex"),
            "{name}: the encoder's frame (left) differs from the vector's hex (right)"
        );
    }
}

#[test]
fn every_proper_prefix_of_a_frame_is_refused() {
    let v = vectors();
    for f in entries(&v, "frames") {
        let name = field(f, "name");
        let bytes = hex(field(f, "hex"));
        for cut in 0..bytes.len() {
            assert!(
                decoded(&bytes[..cut]).is_err(),
                "{name}: the first {cut} of {} bytes decoded",
                bytes.len()
            );
        }
    }
}

#[test]
fn every_refused_frame_is_refused() {
    let v = vectors();
    for f in entries(&v, "refused") {
        let name = field(f, "name");
        if let Ok((kind, json)) = decoded(&hex(field(f, "hex"))) {
            panic!("{name}: decoded as a {kind}: {json}");
        }
    }
}

#[test]
fn names_are_unique() {
    let v = vectors();
    let mut names: Vec<&str> = entries(&v, "frames")
        .iter()
        .chain(entries(&v, "refused"))
        .map(|f| field(f, "name"))
        .collect();
    let total = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), total, "two vectors share a name");
}
