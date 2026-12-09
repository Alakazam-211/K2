//! The fuzz target's seeds (`fuzz/seeds/`): whole files the test builder writes (the container
//! rows' shapes, each version stamp, and the two hostile size claims), and the one DWG fixture
//! copied among them. `tests/fuzz_seeds.rs` writes them; `tests/seeds.rs` checks the committed
//! ones are byte for byte what it writes.

use std::path::{Path, PathBuf};

use super::container::{build, standard};

/// The fixture's name among the seeds.
pub const FIXTURE: &str = "draw_sampler.dwg";

/// Each synthetic seed, its file name and bytes, in a fixed order.
pub fn synthetic() -> Vec<(String, Vec<u8>)> {
    let mut specs = Vec::new();
    specs.push(("standard-AC1032".to_owned(), standard()));
    // the versions the reader reads, and 2000 and 2007 (refused at the version: their refusal path)
    for v in [*b"AC1015", *b"AC1018", *b"AC1021", *b"AC1024", *b"AC1027"] {
        let mut s = standard();
        s.version = v;
        specs.push((String::from_utf8_lossy(&v).into_owned(), s));
    }
    let mut s = standard();
    s.gaps_after = vec![0, 3];
    specs.push(("gaps".to_owned(), s));
    let mut s = standard();
    s.security = 1;
    specs.push(("security".to_owned(), s));
    let mut s = standard();
    s.sections[1].encrypted = true;
    specs.push(("encrypted-section".to_owned(), s));
    let mut s = standard();
    s.sections[0].pages_claimed = Some(4 << 20);
    specs.push(("pages-claimed".to_owned(), s));
    let mut s = standard();
    s.sections[1].size_claimed = Some(8 << 20);
    specs.push(("size-claimed".to_owned(), s));
    specs
        .into_iter()
        .map(|(name, spec)| (format!("synthetic-{name}.dwg"), build(&spec).bytes))
        .collect()
}

/// The committed seeds' folder.
pub fn seeds_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fuzz")
        .join("seeds")
}

/// The fixture: beside this crate in the project it was written in (`../dwg/tests/data`), or in
/// the crate's own repository (`tests/data`).
pub fn fixture_path() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("../dwg/tests/data").join(FIXTURE),
        root.join("tests/data").join(FIXTURE),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Every seed, synthetic and the fixture, written to `dir`; their names.
pub fn write_all(dir: &Path) -> Vec<String> {
    std::fs::create_dir_all(dir).expect("the seeds folder");
    let mut names = Vec::new();
    for (name, bytes) in synthetic() {
        std::fs::write(dir.join(&name), bytes).expect("a seed");
        names.push(name);
    }
    let fixture = fixture_path().expect("the DWG fixture");
    std::fs::copy(fixture, dir.join(FIXTURE)).expect("the fixture among the seeds");
    names.push(FIXTURE.to_owned());
    names.sort();
    names
}
