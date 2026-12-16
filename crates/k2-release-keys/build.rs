//! Picks the update keys this build's verifiers trust, from the brand
//! file's `[update]` table (src/brand_keys.rs says the rule).
//!
//! The brand folder is `K2_BRAND_DIR` when it is set (a relative path is
//! read from the workspace root), else `brand/k2`, as for crates/k2-brand.
//! For our brands (k2, k5 and k5-preview in this repo's own `brand/<id>`:
//! the rule in crates/k2-brand/src/ours.rs) it sets `cfg(k2_own_update_keys)`
//! and `lib.rs` compiles the ceremony's `UPDATER_KEYS` as it is. For any
//! other brand (a copy of brand/k2 in another folder too) it writes
//! `$OUT_DIR/brand_update_keys.rs` from the brand file. A brand file this
//! build can't use, or another brand carrying K2's keys, stops the build
//! with a line that names the file and why.

use std::path::{Path, PathBuf};
use std::{env, fs, process};

#[path = "src/brand_keys.rs"]
mod brand_keys;

fn stop(msg: String) -> ! {
    eprintln!("{msg}");
    process::exit(1);
}

fn clean_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn resolve_brand_dir(raw: Option<&std::ffi::OsStr>, root: &Path) -> PathBuf {
    let joined = match raw {
        Some(d) if !d.is_empty() => root.join(d),
        _ => root.join("brand").join("k2"),
    };
    let cleaned = clean_lexical(&joined);
    let clean_root = clean_lexical(root);
    if let Ok(rel) = cleaned.strip_prefix(&clean_root) {
        return clean_root.join(rel);
    }
    if let (Ok(canon_dir), Ok(canon_root)) = (cleaned.canonicalize(), clean_root.canonicalize()) {
        if let Ok(rel) = canon_dir.strip_prefix(&canon_root) {
            return clean_root.join(rel);
        }
    }
    cleaned
}

fn rerun_if_changed_path(path: &Path, manifest: &Path, root: &Path) -> PathBuf {
    let cleaned = clean_lexical(path);
    let clean_manifest = clean_lexical(manifest);
    let clean_root = clean_lexical(root);
    if let Ok(rel) = cleaned.strip_prefix(&clean_manifest) {
        return rel.to_path_buf();
    }
    let under_root = cleaned
        .strip_prefix(&clean_root)
        .map(Path::to_path_buf)
        .ok()
        .or_else(|| {
            let c_path = cleaned.canonicalize().ok()?;
            let c_root = clean_root.canonicalize().ok()?;
            c_path.strip_prefix(&c_root).ok().map(Path::to_path_buf)
        });
    if let Some(rel_from_root) = under_root {
        if let Ok(manifest_from_root) = clean_manifest.strip_prefix(&clean_root) {
            let mut out = PathBuf::new();
            for comp in manifest_from_root.components() {
                if matches!(comp, std::path::Component::Normal(_)) {
                    out.push("..");
                }
            }
            out.push(rel_from_root);
            return out;
        }
    }
    cleaned
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    fs::write(path, bytes)
}

fn main() {
    println!("cargo:rerun-if-env-changed=K2_BRAND_DIR");
    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed=src/brand_keys.rs");
    println!("cargo:rerun-if-changed=../k2-brand/src/ours.rs");
    println!("cargo::rustc-check-cfg=cfg(k2_own_update_keys)");
    let manifest =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .expect("k2-release-keys lives at crates/k2-release-keys in the workspace");
    let raw_brand_dir = env::var_os("K2_BRAND_DIR");
    let dir = resolve_brand_dir(raw_brand_dir.as_deref(), root);
    let file = dir.join("brand.toml");
    let rerun = rerun_if_changed_path(&file, &manifest, root);
    println!("cargo:rerun-if-changed={}", rerun.display());
    // The tests read the very file this build compiled its keys from.
    println!(
        "cargo:rustc-env=K2_UPDATE_KEYS_BRAND_FILE={}",
        file.display()
    );
    let shown = file
        .strip_prefix(root)
        .unwrap_or(&file)
        .display()
        .to_string();
    let text = fs::read_to_string(&file).unwrap_or_else(|e| {
        stop(format!("brand file {shown}: can't read it ({e}); K2_BRAND_DIR names the folder that holds brand.toml"))
    });
    let lib_rs = fs::read_to_string(manifest.join("src/lib.rs"))
        .unwrap_or_else(|e| stop(format!("k2-release-keys: can't read src/lib.rs ({e})")));
    let (own, retired) =
        brand_keys::own_keys(&lib_rs).unwrap_or_else(|e| stop(format!("k2-release-keys: {e}")));
    let (id, keys) =
        brand_keys::brand_keys(&text).unwrap_or_else(|e| stop(format!("brand file {shown}: {e}")));
    // The app update's file names (app_update_asset): the product's name
    // as a file name, "K2" for brand k2.
    let stem = brand_keys::app_stem(&text)
        .unwrap_or_else(|e| stop(format!("brand file {shown}: {e}")));
    println!("cargo:rustc-env=K2_RELEASE_APP_STEM={stem}");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"))
        .join("brand_update_keys.rs");
    let ours = brand_keys::ours::is_ours(&id, &dir, root);
    match brand_keys::choose(&id, ours, keys, &own, &retired) {
        Ok(brand_keys::Choice::Own) => {
            println!("cargo::rustc-cfg=k2_own_update_keys");
            // k5-preview writes the same line: the text stays as it was, so
            // a k2 build's generated file is unchanged byte for byte.
            if let Err(e) = write_if_changed(
                &out,
                b"// Brand k2 or k5: lib.rs compiles the ceremony's UPDATER_KEYS.\n",
            ) {
                stop(format!("can't write {}: {e}", out.display()));
            }
        }
        Ok(brand_keys::Choice::Brand(keys)) => {
            let rendered = brand_keys::render(&id, &shown, &keys);
            if let Err(e) = write_if_changed(&out, rendered.as_bytes()) {
                stop(format!("can't write {}: {e}", out.display()));
            }
        }
        Err(e) => stop(format!("brand file {shown}: {e}")),
    }
}
