//! Workspace path jailing shared by `k2-docs` and `k2-daemon::fs_routes`.

use std::path::{Component, Path, PathBuf};

/// The jail's words for a path that isn't there (any OS's "not found").
pub fn missing_path_text() -> String {
    format!("Invalid path: {}", std::io::Error::from_raw_os_error(2))
}

/// Jail `rel` under `ws_root`. Relative only; reject empty, abs, `..`,
/// symlink escape. `for_write` allows a not-yet-created leaf whose parent
/// stays inside the root.
pub fn jail_rel_path(ws_root: &str, rel: &str, for_write: bool) -> Result<PathBuf, String> {
    let rel = rel.trim();
    if rel.is_empty() {
        return Err("empty path".to_string());
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err("path must be relative to the workspace".to_string());
    }
    if p.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::Prefix(_) | Component::RootDir
        )
    }) {
        return Err("path must not contain '..'".to_string());
    }
    let root = dunce::canonicalize(Path::new(ws_root))
        .map_err(|e| format!("workspace root unavailable: {e}"))?;
    // `root.join(".")` collapses: components equal root, so `.parent()` is
    // the host parent (escapes). Treat CurDir-only as the workspace root.
    if p.components().all(|c| matches!(c, Component::CurDir)) {
        return Ok(root);
    }
    let target = root.join(p);
    if for_write {
        let parent = target
            .parent()
            .ok_or_else(|| "path has no parent directory".to_string())?;
        if parent.exists() {
            let parent = dunce::canonicalize(parent)
                .map_err(|e| format!("Invalid path: {e}"))?;
            if !parent.starts_with(&root) {
                return Err("path escapes the workspace".to_string());
            }
        } else if parent != root && !parent.starts_with(&root) {
            return Err("path escapes the workspace".to_string());
        }
        // F23: parent jail is enough for a new leaf. An existing leaf
        // symlink would let write_file follow it outside the jail.
        match std::fs::symlink_metadata(&target) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("path escapes the workspace".to_string());
            }
            _ => {}
        }
        Ok(target)
    } else {
        let canon = dunce::canonicalize(&target).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing_path_text()
            } else {
                format!("Invalid path: {e}")
            }
        })?;
        if !canon.starts_with(&root) {
            return Err("path escapes the workspace".to_string());
        }
        Ok(canon)
    }
}
