//! Writes `$OUT_DIR/brand.rs` from one brand file, for `src/lib.rs` to
//! include.
//!
//! The brand folder is `K2_BRAND_DIR` when it is set (a relative path is
//! read from the workspace root), else `brand/k2` at the workspace root.
//! A field the brand file leaves out takes the default brand's value
//! (`brand/k2`), so this reads that file too, except that a brand that
//! isn't ours (not k2 or k5 in this repo's own `brand/<id>`) may not leave
//! out, or take our value for, a field that names us or reaches us
//! (`brand_file.rs`, `SETS_ITS_OWN` and `SETS_ON_PURPOSE`). A brand file
//! this build can't use stops the build with a line that names the file
//! and the field. So does a Windows target for a brand with `cli.no_bash`
//! true.

use std::path::{Path, PathBuf};
use std::{env, process};

#[path = "src/brand_file.rs"]
mod brand_file;

fn main() {
    println!("cargo:rerun-if-env-changed=K2_BRAND_DIR");
    println!("cargo:rerun-if-changed=src/brand_path.rs");
    let manifest =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .expect("k2-brand lives at crates/k2-brand in the workspace");
    let default = root.join("brand").join("k2").join("brand.toml");
    let raw_brand_dir = env::var_os("K2_BRAND_DIR");
    let dir = match brand_file::resolve_brand_dir(raw_brand_dir.as_deref(), root) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            process::exit(1);
        }
    };
    let file = dir.join("brand.toml");
    brand_file::brand_path::print_brand_watches(
        raw_brand_dir.as_deref(),
        &dir,
        &file,
        &manifest,
        root,
    );
    let rerun = |p: &Path| {
        let rel = brand_file::rerun_if_changed_path(p, &manifest, root);
        println!("cargo:rerun-if-changed={}", rel.display());
    };
    rerun(&default);
    // The shared reserved labels (the reader includes this file).
    rerun(&manifest.join("data").join("names-vectors.json"));
    let brand = match brand_file::load(&file, &default) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{e}");
            process::exit(1);
        }
    };
    // No Windows build of a brand with no shell CLI until
    // the k5 program ships on Windows. Windows has only the script today, so
    // such a build would have no command at all.
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if let Some(why) = brand_file::target_refusal(&brand, &target_os) {
        eprintln!("brand file {}: {why}", file.display());
        process::exit(1);
    }
    // The menu bar / tray icon (brand_file_tray.rs): the brand's own with
    // look.icons, else resources/tray-icon.png. Checked here, so a brand
    // never builds with K2's tray icon by accident.
    let tray = brand_file::tray_file::tray_icon_file(&brand, &dir, root);
    brand_file::brand_path::print_file_watch(&tray, &dir, &manifest, root);
    if let Some(why) = brand_file::tray_file::tray_icon_problem(&tray) {
        eprintln!("brand file {}: {why}", file.display());
        process::exit(1);
    }
    let tray_module = match brand_file::tray_file::render_tray(&tray) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("brand file {}: {e}", file.display());
            process::exit(1);
        }
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("brand.rs");
    let rendered = format!("{}\n{tray_module}", brand_file::render(&brand));
    if let Err(e) = brand_file::write_if_changed(&out, rendered.as_bytes()) {
        eprintln!("can't write {}: {e}", out.display());
        process::exit(1);
    }
}
