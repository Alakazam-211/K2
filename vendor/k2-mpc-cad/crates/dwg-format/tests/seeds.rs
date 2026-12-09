//! The committed fuzz seeds (`fuzz/seeds/`) are byte for byte what the test builder writes
//! today, and the fixture's copy is the fixture: a seed can't drift from the code it stands for.

mod support;

use support::seeds::{seeds_dir, write_all};

#[test]
pub fn committed_seeds_are_the_builders() {
    // regenerated into a folder of their own, then compared file by file
    let tmp = std::env::temp_dir().join(format!("dwg-seeds-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let made = write_all(&tmp);
    let mut committed: Vec<String> = std::fs::read_dir(seeds_dir())
        .expect("the committed seeds")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "MANIFEST.md")
        .collect();
    committed.sort();
    assert_eq!(
        committed, made,
        "the committed seeds are the ones the builder writes"
    );
    for name in &made {
        let want = std::fs::read(tmp.join(name)).expect("a seed written");
        let have = std::fs::read(seeds_dir().join(name)).expect("a seed committed");
        assert!(
            want == have,
            "seed {name}: the committed bytes differ from what the builder writes ({} vs {} bytes)",
            have.len(),
            want.len()
        );
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
