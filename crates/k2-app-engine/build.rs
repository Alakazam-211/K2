//! The helper reports the product version (the daemon's), so a helper and
//! a daemon from one release always agree and release.sh bumps one file.
use std::fs;

fn main() {
    let manifest = "../k2-daemon/Cargo.toml";
    println!("cargo:rerun-if-changed={manifest}");
    let text = fs::read_to_string(manifest).expect("read crates/k2-daemon/Cargo.toml");
    let version = text
        .lines()
        .find_map(|l| {
            l.strip_prefix("version = \"")
                .and_then(|r| r.strip_suffix('"'))
        })
        .expect("k2-daemon Cargo.toml has a version line");
    // x.y.z, or a release candidate x.y.z-rc.N (N from 1; the release
    // tooling's scripts/lib/rc-version.sh): nothing else.
    let ok = {
        let (core, rc) = match version.split_once("-rc.") {
            Some((c, n)) => (c, Some(n)),
            None => (&version[..], None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        parts.len() == 3
            && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            && rc.is_none_or(|n| !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
    };
    assert!(ok, "k2-daemon version must be plain x.y.z or x.y.z-rc.N, got {version}");
    println!("cargo:rustc-env=K2_PRODUCT_VERSION={version}");
}
