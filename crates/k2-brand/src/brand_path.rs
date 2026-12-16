//! Shared `K2_BRAND_DIR` filesystem resolution and `cargo:rerun-if-changed`
//! path normalization for `k2-brand`, `k2-release-keys`, and `src-tauri`.
//!
//! Never folds `..` lexically before OS filesystem resolution:
//! - A symlinked parent (`<repo>/brand/link/../k5` where `link -> /partners/current`)
//!   resolves via the symlink target (`/partners/k5`), never `<repo>/brand/k5`.
//! - A missing intermediate component (`<repo>/brand/missing/../k5`) fails loudly
//!   instead of silently collapsing to `<repo>/brand/k5`.

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Resolve `K2_BRAND_DIR` (relative to `root`, or absolute) as the filesystem
/// sees it via `fs::canonicalize`. Fails loudly if the directory or any
/// intermediate component does not exist.
///
/// Relative `brand/k5`, `./brand/k5/`, and absolute `<repo>/brand/k5` all
/// canonicalize to the exact same path, while symlinked parents and external
/// partner directories resolve to their real filesystem target.
pub fn resolve_brand_dir(raw: Option<&OsStr>, root: &Path) -> Result<PathBuf, String> {
    let joined = match raw {
        Some(d) if !d.is_empty() => root.join(d),
        _ => root.join("brand").join("k2"),
    };
    fs::canonicalize(&joined).map_err(|e| {
        format!(
            "brand folder {}: can't read it ({e}); K2_BRAND_DIR names the folder that holds brand.toml",
            joined.display()
        )
    })
}

/// Express `path` relative to `manifest` (`CARGO_MANIFEST_DIR`) for
/// `cargo:rerun-if-changed=` when the filesystem-resolved `path` lies inside
/// the filesystem-resolved `manifest` or workspace `root`. Never folds `..`
/// lexically before resolving symlinks.
///
/// If `path` resolves outside `root` (such as an out-of-tree partner brand or
/// a symlink target outside `root`), returns the canonicalized path. If
/// `path` does not exist on disk, returns `path` unchanged without folding.
pub fn rerun_if_changed_path(path: &Path, manifest: &Path, root: &Path) -> PathBuf {
    let Ok(c_path) = fs::canonicalize(path) else {
        return path.to_path_buf();
    };
    let Ok(c_manifest) = fs::canonicalize(manifest) else {
        return c_path;
    };
    if let Ok(rel) = c_path.strip_prefix(&c_manifest) {
        return rel.to_path_buf();
    }
    let Ok(c_root) = fs::canonicalize(root) else {
        return c_path;
    };
    if let (Ok(rel_from_root), Ok(manifest_from_root)) = (
        c_path.strip_prefix(&c_root),
        c_manifest.strip_prefix(&c_root),
    ) {
        let mut out = PathBuf::new();
        for comp in manifest_from_root.components() {
            if matches!(comp, Component::Normal(_)) {
                out.push("..");
            }
        }
        out.push(rel_from_root);
        return out;
    }
    c_path
}
