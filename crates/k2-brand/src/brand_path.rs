//! Shared `K2_BRAND_DIR` filesystem resolution and `cargo:rerun-if-changed`
//! path normalization for `k2-brand`, `k2-release-keys`, and `src-tauri`.
//!
//! Never folds `..` lexically before OS filesystem resolution:
//! - A symlinked parent (`<repo>/brand/link/../k5` where `link -> /partners/current`)
//!   resolves via the symlink target (`/partners/k5`), never `<repo>/brand/k5`.
//! - A missing intermediate component (`<repo>/brand/missing/../k5`) fails loudly
//!   instead of silently collapsing to `<repo>/brand/k5`.
//! - When the brand selector traverses any symlink (or `brand.toml` itself is a
//!   symlink), Cargo watches both the resolved file and a nonexistent sentinel
//!   path so repointing a link (even to a file with an older mtime) always
//!   re-evaluates the build script, while normal non-symlink selectors emit
//!   only clean manifest-relative watches.

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Nonexistent relative path emitted as `cargo:rerun-if-changed=` ONLY when a
/// brand selector (or `brand.toml` / tray icon) traverses a symlink. Because
/// this file never exists, Cargo re-runs the build script on the next build
/// even if a symlink is retargeted to a file with an older mtime.
pub const SYMLINK_FORCE_REEVAL_WATCH: &str = ".k2-brand-symlink-force-reeval";

/// Strip a Windows `\\?\` verbatim drive prefix (e.g. `\\?\C:\repo\brand\k5`
/// -> `C:\repo\brand\k5`) when it is safe as an ordinary Win32 path:
/// - starts with `\\?\<ASCII-letter>:\` (never UNC `\\?\UNC\...`),
/// - contains no `/`, `.`, or `..` segments,
/// - stripped length < 248 (leaving MAX_PATH headroom for files inside),
/// - no segment ends with a space or dot,
/// - no segment stem is a Windows reserved device name.
#[allow(dead_code)]
pub fn strip_verbatim_prefix_str(s: &str) -> Option<&str> {
    let rest = s.strip_prefix(r"\\?\")?;
    let bytes = rest.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
    {
        return None;
    }
    if rest.len() >= 248 || rest.contains('/') {
        return None;
    }
    for seg in rest[3..].split('\\') {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." || seg.ends_with(' ') || seg.ends_with('.') {
            return None;
        }
        let stem = seg.split('.').next().unwrap_or(seg);
        if is_windows_reserved_device(stem) {
            return None;
        }
    }
    Some(rest)
}

#[allow(dead_code)]
fn is_windows_reserved_device(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

#[cfg(windows)]
fn normalize_canonical(path: PathBuf) -> PathBuf {
    if let Some(s) = path.to_str() {
        if let Some(stripped) = strip_verbatim_prefix_str(s) {
            return PathBuf::from(stripped);
        }
    }
    path
}

#[cfg(not(windows))]
fn normalize_canonical(path: PathBuf) -> PathBuf {
    path
}

/// Resolve `K2_BRAND_DIR` (relative to `root`, or absolute) as the filesystem
/// sees it via `fs::canonicalize`. Fails loudly if the directory or any
/// intermediate component does not exist.
///
/// Relative `brand/k5`, `./brand/k5/`, and absolute `<repo>/brand/k5` all
/// canonicalize to the exact same path, while symlinked parents and external
/// partner directories resolve to their real filesystem target.
pub fn resolve_brand_dir(raw: Option<&OsStr>, root: &Path) -> Result<PathBuf, String> {
    let joined = raw_brand_dir(raw, root);
    fs::canonicalize(&joined)
        .map(normalize_canonical)
        .map_err(|e| {
            format!(
                "brand folder {}: can't read it ({e}); K2_BRAND_DIR names the folder that holds brand.toml",
                joined.display()
            )
        })
}

fn raw_brand_dir(raw: Option<&OsStr>, root: &Path) -> PathBuf {
    match raw {
        Some(d) if !d.is_empty() => root.join(d),
        _ => root.join("brand").join("k2"),
    }
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn path_has_symlink_component(start: &Path, rel: &Path) -> bool {
    let mut cur = start.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir => {
                cur.push(comp);
            }
            Component::ParentDir => {
                cur.push(comp);
            }
            Component::Normal(seg) => {
                cur.push(seg);
                if is_symlink(&cur) {
                    return true;
                }
            }
        }
    }
    false
}

/// Whether selecting the brand via `raw` (against workspace `root`) traverses
/// any symlink component inside the selector or at `brand.toml`.
///
/// For in-repo selectors (relative paths or absolute paths prefixed by `root`
/// or `canonicalize(root)`), only components *within* the workspace are checked
/// so OS-level symlinks above the checkout (e.g. `/var -> /private/var`) do
/// not trigger false positives on ordinary `brand/k2` or `brand/k5` builds.
pub fn selector_traverses_symlink(
    raw: Option<&OsStr>,
    resolved_dir: &Path,
    root: &Path,
) -> bool {
    let joined = raw_brand_dir(raw, root);
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());

    let dir_has_link = match raw.filter(|v| !v.is_empty()) {
        None => path_has_symlink_component(&canon_root, Path::new("brand/k2")),
        Some(v) => {
            let p = Path::new(v);
            if p.is_relative() {
                path_has_symlink_component(&canon_root, p)
            } else if let Ok(rel) = p.strip_prefix(root) {
                path_has_symlink_component(&canon_root, rel)
            } else if let Ok(rel) = p.strip_prefix(&canon_root) {
                path_has_symlink_component(&canon_root, rel)
            } else {
                path_has_symlink_component(Path::new(""), p)
            }
        }
    };

    dir_has_link
        || is_symlink(&joined)
        || is_symlink(&joined.join("brand.toml"))
        || is_symlink(&resolved_dir.join("brand.toml"))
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
        return normalize_canonical(c_path);
    };
    if let Ok(rel) = c_path.strip_prefix(&c_manifest) {
        return rel.to_path_buf();
    }
    let Ok(c_root) = fs::canonicalize(root) else {
        return normalize_canonical(c_path);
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
    normalize_canonical(c_path)
}

/// Compute all `cargo:rerun-if-changed` paths for the selected brand file.
///
/// Normal non-symlink selectors return only the single normalized path for
/// `brand_file`. Selectors that traverse any symlink also include the raw
/// selector path and [`SYMLINK_FORCE_REEVAL_WATCH`] so repointing a symlink
/// (even to an older-mtime file) always re-runs `build.rs`.
pub fn brand_watch_paths(
    raw: Option<&OsStr>,
    resolved_dir: &Path,
    brand_file: &Path,
    manifest: &Path,
    root: &Path,
) -> Vec<PathBuf> {
    let mut watches = vec![rerun_if_changed_path(brand_file, manifest, root)];
    if selector_traverses_symlink(raw, resolved_dir, root) {
        let joined = raw_brand_dir(raw, root);
        if !watches.contains(&joined) {
            watches.push(joined.clone());
        }
        let joined_toml = joined.join("brand.toml");
        if !watches.contains(&joined_toml) {
            watches.push(joined_toml);
        }
        watches.push(PathBuf::from(SYMLINK_FORCE_REEVAL_WATCH));
    }
    watches
}

/// Emit `cargo:rerun-if-changed=` lines for the selected brand.
#[allow(dead_code)]
pub fn print_brand_watches(
    raw: Option<&OsStr>,
    resolved_dir: &Path,
    brand_file: &Path,
    manifest: &Path,
    root: &Path,
) {
    for p in brand_watch_paths(raw, resolved_dir, brand_file, manifest, root) {
        println!("cargo:rerun-if-changed={}", p.display());
    }
}

/// Emit `cargo:rerun-if-changed=` for a non-brand file (such as the tray icon),
/// also forcing re-evaluation if the file itself or its parent under `base` is
/// a symlink.
#[allow(dead_code)]
pub fn print_file_watch(path: &Path, base: &Path, manifest: &Path, root: &Path) {
    let rel = rerun_if_changed_path(path, manifest, root);
    println!("cargo:rerun-if-changed={}", rel.display());
    let has_link = is_symlink(path)
        || path
            .strip_prefix(base)
            .ok()
            .is_some_and(|sub| path_has_symlink_component(base, sub));
    if has_link {
        println!("cargo:rerun-if-changed={SYMLINK_FORCE_REEVAL_WATCH}");
    }
}
