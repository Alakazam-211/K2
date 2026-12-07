//! K5 Handover.app's binary carries this build's brand mark (a brand-k5
//! build: `k5`). The signer and K2 0.46.20's peer check read the mark
//! from the file (`k2_brand::mark::find_mark_in`); a binary without it is
//! refused. `main` keeps it with `k2_brand::mark::keep()`, first, like
//! k2-ptyd, k2-node and k2-app-engine.

/// The built binary, read as bytes (nothing is run).
#[test]
fn the_built_helper_carries_this_builds_brand_mark() {
    let bin = env!("CARGO_BIN_EXE_k5-handover");
    let bytes = std::fs::read(bin).expect("the built helper");
    assert_eq!(k2_brand::mark::find_mark_in(&bytes).as_deref(), Some(k2_brand::BRAND_ID), "{bin} carries no brand mark of this build");
}

/// The call is `main`'s first statement, so no early return skips it and
/// the linker always keeps the mark.
#[test]
fn main_keeps_the_mark_first() {
    let src = include_str!("../src/main.rs");
    let body = src.split_once("fn main() {").expect("fn main").1;
    let first = body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//")).expect("a first statement");
    // The call's text, spelled in two pieces so this test isn't itself a
    // keep() call outside main.rs to the mark-static gate.
    assert_eq!(first, concat!("k2_brand::mark::", "keep();"));
}
