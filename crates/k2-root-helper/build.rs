//! The helper reports the product version (the daemon's), so a helper and
//! a daemon from one release always agree and release.sh bumps one file.
//!
//! It also carries the shell CLI (`cli/k2` as this brand ships it,
//! `k2_brand::bridge::shell_for_this_brand`; `helper cli-refresh`): the build
//! refuses a CLI whose `K2_CLI_VERSION` is not the product version (a
//! helper must never write an off-version CLI as root), and exports the
//! CLI's sha256 (`helper version` → `cliSha256`, which the daemon compares
//! with its own embedded copy before it asks for a refresh). The CLI goes
//! in deflate-compressed (`$OUT_DIR/k2-cli.deflate`, see core.rs).
//!
//! A brand with `[cli] no_bash` true (`k2_brand::CLI_NO_BASH`) carries no
//! shell CLI: the build sets `cfg(k2_no_bash)`, never reads `cli/k2`,
//! writes no `k2-cli.deflate` and exports no `K2_CLI_SHA256`, so
//! `cli-refresh` answers skipped. Our brand still reads it and still
//! refuses an off-version one.
use std::fs;

use sha2::Digest;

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

    println!("cargo:rerun-if-env-changed=K2_BRAND_DIR");
    println!("cargo::rustc-check-cfg=cfg(k2_no_bash)");
    if k2_brand::CLI_NO_BASH {
        println!("cargo::rustc-cfg=k2_no_bash");
        return;
    }

    // The repo's script file, as this brand carries it: brand k2's is
    // cli/k2 byte for byte; every other brand's is its own copy
    // (k2_brand::bridge::shell_for_this_brand, the one rule the k5
    // program's and the daemon's copies follow), so `cli-refresh` never
    // writes K2's guard or K2's feeds to another brand's command. The
    // version check, the sha256 and the deflate below are all of these
    // bytes, the ones the helper carries.
    let cli_path = "../../cli/k2";
    println!("cargo:rerun-if-changed={cli_path}");
    let cli = fs::read(cli_path).expect("read cli/k2");
    let cli = k2_brand::bridge::shell_for_this_brand(&cli).unwrap_or_else(|e| panic!("{e}"));
    let cli_version = String::from_utf8_lossy(&cli[..cli.len().min(16 * 1024)])
        .lines()
        .take(30)
        .find_map(|l| l.strip_prefix("K2_CLI_VERSION=").map(|v| v.trim().trim_matches('"').to_string()))
        .expect("cli/k2 has a K2_CLI_VERSION line in its first 30");
    assert_eq!(
        cli_version, version,
        "cli/k2 K2_CLI_VERSION ({cli_version}) must equal the product version ({version}); \
         release.sh bumps both"
    );
    let sha = sha2::Sha256::digest(&cli);
    let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=K2_CLI_SHA256={hex}");

    // The helper carries the CLI deflate-compressed (0.46.18): raw, the
    // ~6 MB script was most of 0.46.17's 8.8 MB helper, over the 8 MiB
    // self-update cap every helper up to 0.46.17 enforces. Deterministic
    // (miniz_oxide, fixed level), so every builder makes the same bytes.
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut z, &cli).expect("deflate cli/k2");
    let packed = z.finish().expect("deflate cli/k2");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("k2-cli.deflate");
    if fs::read(&out).ok().as_deref() != Some(packed.as_slice()) {
        fs::write(&out, &packed).expect("write k2-cli.deflate");
    }
}
