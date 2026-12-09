//! The kit this host is built on, from its own manifest beside it: the host prints it first,
//! so a row can't run against the wrong kit.
fn main() {
    let manifest = std::path::Path::new("../kit/crates/base/Cargo.toml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let text = std::fs::read_to_string(manifest).expect("the kit's manifest at ../kit/crates/base");
    let version = text
        .lines()
        .find_map(|l| {
            l.strip_prefix("version = \"")
                .and_then(|r| r.strip_suffix('"'))
        })
        .expect("the kit's version line");
    println!("cargo:rustc-env=XVER_KIT_VERSION={version}");
}
