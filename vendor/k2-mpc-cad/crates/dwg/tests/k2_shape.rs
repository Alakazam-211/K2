//! A host's calls, in the shape K2's daemon makes them (its `crates/k2-daemon/src/docs/cad.rs`
//! at the 0.46.18 line: the imports at cad.rs:52, the opened drawing kept as `Arc<DwgDrawing>`
//! at cad.rs:289, the open at cad.rs:354, the reads at cad.rs:374 and after). If a change to
//! this crate's layout or types breaks that shape, this row stops compiling or fails; each
//! read's output is the one this crate gave before the format reader stood alone (its length
//! and an FNV-1a digest of what a host prints and returns).

use std::sync::Arc;

use k2_mpc_cad_model::draw::{DrawSource, NoXrefs};
use k2_mpc_cad_model::reads::{self, ReadOut};
use k2_mpc_cad_model::CadError;
use k2_mpc_dwg::drawing::DwgDrawing;

/// cad.rs:289: the opened drawing is shared across threads in a host's cache.
enum Opened {
    Dwg(Arc<DwgDrawing>),
}

fn shared<T: Send + Sync + 'static>() {}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// What a host takes from a read: the text it prints, the data, its shape and the next call.
fn seen(r: &ReadOut) -> String {
    format!("{}|{:?}|{:?}|{:?}", r.stdout, r.data, r.spec, r.next)
}

/// Each read, as (verb, length, digest) of what a host takes from it: as v0.5.0 gave them (the
/// same row run on v0.5.0's code).
const SEEN: [(&str, usize, u64); 5] = [
    ("draw header", 7536, 0xc600_5159_1eab_5517),
    ("draw page", 78831, 0x5c4d_d585_bd1b_f251),
    ("drawing info", 1952, 0x038d_a786_109e_b885),
    ("layer list", 1959, 0x9145_2150_ce29_912b),
    ("block list", 1010, 0xd15d_83e3_2c27_19d3),
];

#[test]
pub fn k2_daemon_call_shape() {
    shared::<DwgDrawing>();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/draw_sampler.dwg");
    let bytes =
        std::fs::read(&p).unwrap_or_else(|e| panic!("k2_daemon_call_shape: {}: {e}", p.display()));
    // cad.rs:354
    let opened: Result<DwgDrawing, CadError> =
        DwgDrawing::open(&bytes, &k2_mpc_dwg::Limits::default());
    let opened =
        Opened::Dwg(Arc::new(opened.unwrap_or_else(|e| {
            panic!("k2_daemon_call_shape: refused: {}", e.summary())
        })));
    // cad.rs:374: the reads, with the version a host passes to the draw verbs
    let Opened::Dwg(d) = &opened;
    let d: &DwgDrawing = d;
    let a = ["--version", "1"];
    let reads: [(&str, Result<ReadOut, CadError>); 5] = [
        (
            "draw header",
            k2_mpc_cad_model::draw::header(d, &a, &NoXrefs),
        ),
        (
            "draw page",
            k2_mpc_cad_model::draw::page(d, &["--version", "1", "--space", "model"]),
        ),
        ("drawing info", Ok(reads::info(d.doc(), Vec::new()))),
        ("layer list", reads::layer_list(d.doc(), &[])),
        ("block list", reads::block_list(d.doc(), &[])),
    ];
    let mut got = Vec::new();
    for (verb, r) in reads {
        let r = r.unwrap_or_else(|e| panic!("k2_daemon_call_shape: {verb}: {}", e.summary()));
        let s = seen(&r);
        assert!(!s.is_empty(), "k2_daemon_call_shape: {verb}: no output");
        println!("k2-shape {verb}: len {} fnv {:016x}", s.len(), fnv(&s));
        got.push((verb, s.len(), fnv(&s)));
    }
    assert!(
        got.iter().zip(SEEN).all(|(g, w)| *g == w),
        "k2_daemon_call_shape: the reads differ from before: got {got:?}"
    );
}
