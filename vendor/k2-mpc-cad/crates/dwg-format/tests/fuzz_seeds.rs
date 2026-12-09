//! Writes the fuzz target's seeds (`fuzz/seeds/`, but for its `MANIFEST.md`) to `DWG_SEEDS_OUT`:
//! run by name (`DWG_SEEDS_OUT=DIR cargo test -p dwg-format --test fuzz_seeds`), never by a plain
//! `cargo test`. `tests/seeds.rs` checks the committed seeds are what this writes.

mod support;

#[test]
fn write_the_seeds() {
    let out = std::env::var_os("DWG_SEEDS_OUT")
        .expect("run by name with DWG_SEEDS_OUT=DIR: the folder the seeds are written to");
    let names = support::seeds::write_all(std::path::Path::new(&out));
    println!("seeds written: {}", names.len());
    assert_eq!(names.len(), 12, "the twelve seeds: {names:?}");
}
