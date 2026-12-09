//! Rows of hunk parity (feature `native`): an edit's hunks end the same way on both engines,
//! the same text after it or the same kit error (its id and its hunk's problem and index), for
//! every shape: a start after its end, hunks out of order, overlapping ones, two insertions at
//! one offset, touching ones, an empty insertion, an offset off a scalar boundary or past the
//! text, none at all. The kit checks the hunks before either engine (its documented contract,
//! [`crate::text::diff::validate`]), so both refuse alike.
//!
//! The backstop: hunks reaching the native engine unchecked (no kit entry passes it any; a row
//! calls the adapter directly) are refused with the kit's own error, the kind and hunk index
//! the kit's check names, never a fixed one.
//!
//! Plant (`MPC_ADAPTER_PLANT`, the adapter's): `hunk-check-skipped`, the kit's check skipped on
//! the native path, caught alone by the shape row and the random row at their `the engines end
//! alike` asserts (the engine takes an empty insertion the kit refuses).

use super::adapter_plant::{under, AdapterPlant};
use super::EngineDoc as _;
use super::NativeDoc;
use crate::text::diff::{self, Hunk, HunkError};
use crate::{Doc, DocError, Edit, EngineChoice, Kind, Schema, StoreSecret};

const S: Schema = Schema {
    name: "t",
    roots: &[("t", Kind::Text)],
};

/// What an edit came to: the text after it, or the kit error it was refused with.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Text(String),
    Refused {
        id: &'static str,
        hunk: Option<HunkError>,
    },
}

fn refused(e: &DocError) -> Outcome {
    Outcome::Refused {
        id: crate::errors::Refusal::report(e).id(),
        hunk: match e {
            DocError::Hunk(h) => Some(h.clone()),
            _ => None,
        },
    }
}

/// A refusal for an empty insertion: the kit's own rule (the engine takes one).
fn empty_refusal(o: &Outcome) -> bool {
    let Outcome::Refused { hunk, .. } = o else {
        return false;
    };
    matches!(hunk, Some(HunkError::Empty { .. }))
}

fn h(start: usize, end: usize, insert: &str) -> Hunk {
    Hunk {
        start,
        end,
        insert: insert.into(),
    }
}

fn edit(hunks: Vec<Hunk>) -> Vec<Edit> {
    vec![Edit::Text {
        root: "t".into(),
        hunks,
    }]
}

/// A kit doc on `choice` holding `body`, its sampled edit check off.
fn kit_doc(choice: EngineChoice, body: &str) -> Doc {
    // a native doc in the engine's single-writer mode, as every native doc a host has
    let mut d = match choice {
        EngineChoice::Yrs => Doc::new(S).unwrap(),
        EngineChoice::Native { .. } => {
            Doc::new_native_detached(S, crate::NativeKeys::new([9; 32], [0x71; 32]))
                .unwrap()
                .0
        }
    };
    d.set_edit_check_every(0);
    d.edit_as(2, &edit(vec![h(0, 0, body)])).unwrap();
    d
}

fn native_choice() -> EngineChoice {
    EngineChoice::Native {
        digest_key: [9; 32],
        store_secret: StoreSecret::from_bytes([0x71; 32]),
    }
}

/// `hunks` on a kit doc of `choice` holding `body`, through the kit's edit (every edit path's
/// body).
fn kit_outcome(choice: EngineChoice, body: &str, hunks: &[Hunk]) -> Outcome {
    let mut d = kit_doc(choice, body);
    match d.edit_applied(3, &edit(hunks.to_vec())) {
        Ok(_) => Outcome::Text(d.text("t").unwrap()),
        Err(e) => refused(&e),
    }
}

/// What the kit's contract says `hunks` on `body` come to: the check's error, or the text.
fn contract(body: &str, hunks: &[Hunk]) -> Outcome {
    match diff::validate(body, hunks) {
        Ok(()) => Outcome::Text(diff::apply(body, hunks)),
        Err(e) => refused(&DocError::Hunk(e)),
    }
}

/// A native adapter (no kit doc around it) holding `body`.
fn native_adapter(body: &str) -> NativeDoc {
    let mut d = NativeDoc::new_detached(&S, [9; 32], StoreSecret::from_bytes([0x71; 32]))
        .unwrap()
        .0;
    d.edit_as(2, &edit(vec![h(0, 0, body)])).unwrap();
    d
}

fn body() -> String {
    "abc \u{e9}\u{6f22}\u{1f600} def\n".repeat(3)
}

/// Each shape, once per engine: the same text after it, or the same kit error and hunk index,
/// and that is what the kit's contract says.
#[test]
fn each_hunk_shape_ends_alike_on_both_engines() {
    under(AdapterPlant::HunkCheckSkipped, hunk_shapes);
}

fn hunk_shapes() {
    let body = body();
    let len = body.len();
    let two = body.find('\u{e9}').unwrap();
    let cases: Vec<(&str, Vec<Hunk>)> = vec![
        ("a start after its end", vec![h(3, 1, "")]),
        (
            "a start after its end, second",
            vec![h(0, 1, "x"), h(3, 1, "")],
        ),
        ("out of order", vec![h(10, 12, ""), h(0, 1, "")]),
        ("overlapping", vec![h(0, 5, ""), h(3, 8, "")]),
        (
            "two insertions at one offset",
            vec![h(4, 4, "a"), h(4, 4, "b")],
        ),
        (
            "two insertions at one offset after a hunk",
            vec![h(0, 1, "x"), h(4, 4, "a"), h(4, 4, "b")],
        ),
        (
            "touching: a delete, then an insertion at its end",
            vec![h(0, 3, ""), h(3, 3, "x")],
        ),
        (
            "touching: an insertion, then a delete from its point",
            vec![h(3, 3, "x"), h(3, 5, "")],
        ),
        ("touching replaces", vec![h(0, 2, "A"), h(2, 4, "B")]),
        ("apart", vec![h(0, 1, "X"), h(20, 22, "Y")]),
        ("an empty insertion", vec![h(4, 4, "")]),
        ("off a scalar boundary", vec![h(two + 1, two + 1, "x")]),
        ("past the text", vec![h(0, 1, "x"), h(len, len + 1, "")]),
        ("no hunks", vec![]),
    ];
    for (what, hunks) in cases {
        let yrs = kit_outcome(EngineChoice::Yrs, &body, &hunks);
        let native = kit_outcome(native_choice(), &body, &hunks);
        assert_eq!(yrs, native, "row: {what}: the engines end alike");
        assert_eq!(
            yrs,
            contract(&body, &hunks),
            "row: {what}: as the contract says"
        );
    }
}

/// The backstop: hunks given to the native adapter directly (no kit check before it) that the
/// engine refuses are refused with the kit check's error, its kind and hunk index, and leave
/// the text as it was.
#[test]
fn the_engines_hunk_refusals_are_named_as_the_kit_check_names_them() {
    let body = body();
    let len = body.len();
    let two = body.find('\u{e9}').unwrap();
    let cases: Vec<(&str, Vec<Hunk>)> = vec![
        ("a start after its end", vec![h(0, 1, "x"), h(3, 1, "")]),
        ("out of order", vec![h(10, 12, ""), h(0, 1, "")]),
        ("overlapping", vec![h(0, 5, ""), h(3, 8, "")]),
        (
            "two insertions at one offset, third",
            vec![h(0, 1, "x"), h(4, 4, "a"), h(4, 4, "b")],
        ),
        (
            "off a scalar boundary",
            vec![h(0, 1, "x"), h(two + 1, two + 1, "y")],
        ),
        ("past the text", vec![h(0, 1, "x"), h(len, len + 1, "")]),
    ];
    for (what, hunks) in cases {
        let want = diff::validate(&body, &hunks).unwrap_err();
        let mut d = native_adapter(&body);
        let got = d.edit_as(3, &edit(hunks));
        assert!(
            matches!(&got, Err(DocError::Hunk(e)) if *e == want),
            "row: {what}: named as the kit check names it: {:?}, want {want:?}",
            got.as_ref().map(|_| ())
        );
        assert_eq!(d.text("t").unwrap(), body, "row: {what}: nothing applied");
    }
}

/// splitmix64: a seeded, deterministic stream.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// 0 to 4 hunks on a text of `len` bytes: mostly sorted, touching or apart, with insertions at
/// one offset, empty insertions, a start after its end, a swapped pair, offsets off a scalar
/// boundary and past the text mixed in.
fn random_hunks(rng: &mut Rng, len: usize) -> Vec<Hunk> {
    const INSERTS: [&str; 5] = ["", "x", "\u{e9}", "yz", "\n"];
    let n = rng.below(5);
    let mut out: Vec<Hunk> = Vec::with_capacity(n);
    let mut at = rng.below(4);
    for _ in 0..n {
        let insert = INSERTS[rng.below(INSERTS.len())];
        let last_insertion = out.last().filter(|l| l.is_insertion()).map(|l| l.start);
        let hunk = match (rng.below(8), last_insertion) {
            // another insertion at the last one's offset
            (0, Some(p)) => h(p, p, insert),
            // a start after its end
            (1, _) => h(at + 2, at, insert),
            _ => {
                let start = at + rng.below(3);
                h(start, start + rng.below(4), insert)
            }
        };
        at = hunk.end.max(hunk.start);
        out.push(hunk);
    }
    if out.len() >= 2 && rng.below(6) == 0 {
        let i = rng.below(out.len() - 1);
        out.swap(i, i + 1);
    }
    // keep most within the text (one byte past it now and then)
    for x in &mut out {
        x.start = x.start.min(len + 1);
        x.end = x.end.min(len + 1);
    }
    out
}

/// Random hunk lists, each on both engines through the kit's edit: the same text or the same
/// kit error and hunk index, as the contract says; and on the native adapter directly, every
/// refusal is the kit check's error (it takes only what the check takes, or an empty insertion,
/// which only the kit refuses). Every class of outcome is reached.
#[test]
fn random_hunk_lists_end_alike_on_both_engines() {
    under(AdapterPlant::HunkCheckSkipped, random_hunk_lists);
}

fn random_hunk_lists() {
    let body = "ab \u{e9}\u{6f22}\u{1f600} cd\nef\n".to_owned();
    let mut rng = Rng(0x6b68_756e_6b00_0001);
    let (mut taken, mut order, mut range, mut empty, mut same_spot) = (0, 0, 0, 0, 0);
    for case in 0..400 {
        let hunks = random_hunks(&mut rng, body.len());
        same_spot += usize::from(
            hunks
                .windows(2)
                .any(|w| w[0].is_insertion() && w[1].is_insertion() && w[0].start == w[1].start),
        );
        let want = contract(&body, &hunks);
        match &want {
            Outcome::Text(_) => taken += 1,
            Outcome::Refused { hunk, .. } => match hunk {
                Some(HunkError::Order { .. }) => order += 1,
                Some(HunkError::Range { .. }) => range += 1,
                Some(HunkError::Empty { .. }) => empty += 1,
                None => {}
            },
        }
        let yrs = kit_outcome(EngineChoice::Yrs, &body, &hunks);
        let native = kit_outcome(native_choice(), &body, &hunks);
        assert_eq!(yrs, native, "case {case}: {hunks:?}: the engines end alike");
        assert_eq!(yrs, want, "case {case}: {hunks:?}: as the contract says");
        let mut d = native_adapter(&body);
        match d.edit_as(3, &edit(hunks.clone())) {
            Err(e) => assert_eq!(
                refused(&e),
                want,
                "case {case}: {hunks:?}: the backstop names it as the kit check does"
            ),
            Ok(_) => assert!(
                matches!(&want, Outcome::Text(_)) || empty_refusal(&want),
                "case {case}: {hunks:?}: the adapter took what the kit refuses: {want:?}"
            ),
        }
    }
    println!(
        "random hunk lists: taken {taken}, order {order}, range {range}, empty {empty}, \
         two insertions at one offset {same_spot}"
    );
    for (class, n) in [
        ("taken", taken),
        ("order", order),
        ("range", range),
        ("empty", empty),
        ("two insertions at one offset", same_spot),
    ] {
        assert!(n > 0, "the random lists reach every class: none {class}");
    }
}
