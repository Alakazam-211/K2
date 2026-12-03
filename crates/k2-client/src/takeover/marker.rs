//! The takeover marker as the takeover sees it (plan-k2-to-k5-migration-v1,
//! Amendment 3: M2 where, M3 encoding, M4 fields). The bridge's reader
//! (I2) answers "does another program own this home now?" from it.
//!
//! **Its one writer is the new daemon** (K2's ruling 11-24: L4's
//! `home_move::finish_after_ready`, right after `set_ready()`, through
//! L3's writer; that covers headless boxes too). The takeover only waits
//! for it ([`present`], in the RESOLVED new home, Amendment 4.3) and never
//! writes or removes it. [`render`] and [`write`] are the format, for the
//! tests and the rig's stand-in daemon (`examples/takeover_rig.rs`).

use std::path::{Path, PathBuf};

use super::os::{Kind, Os};

pub const FILE_NAME: &str = "takeover.json";
pub const MARKER: &str = "k5-home-takeover";
pub const VERSION: u32 = 1;
pub const MAX_BYTES: usize = 4096;

/// The marker's fields (M4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields<'a> {
    pub owner_binary: &'a Path,
    pub owner_kind: &'a str,
    pub owner_id: &'a str,
    pub moved_from: &'a Path,
    pub moved_at: u64,
    pub by_version: &'a str,
}

/// The marker's bytes, or why there can't be one (M7: a program path
/// that isn't UTF-8 gets no marker).
pub fn render(f: &Fields<'_>) -> Result<String, String> {
    let utf8 = |p: &Path, what: &str| p.to_str().map(str::to_string).ok_or(format!("{what} is not UTF-8"));
    let binary = utf8(f.owner_binary, "owner.binary")?;
    if binary.is_empty() || !f.owner_binary.is_absolute() {
        return Err("owner.binary must be an absolute path".into());
    }
    let obj = serde_json::json!({
        "marker": MARKER,
        "v": VERSION,
        "owner": {"binary": binary, "kind": f.owner_kind, "id": f.owner_id},
        "movedFrom": utf8(f.moved_from, "movedFrom")?,
        "movedAt": f.moved_at,
        "byVersion": f.by_version,
    });
    let text = obj.to_string();
    if text.len() > MAX_BYTES {
        return Err(format!("the marker would be {} bytes, more than {MAX_BYTES}", text.len()));
    }
    Ok(text)
}

/// The real folder a home name reaches: itself, or a link's target (one
/// level, as the reader reads it; a relative target is read from the
/// link's folder).
pub fn real_home(os: &dyn Os, home: &Path) -> PathBuf {
    match os.kind(home) {
        Kind::Link(t) if t.is_absolute() => t,
        Kind::Link(t) => home.parent().map(|p| p.join(&t)).unwrap_or(t),
        _ => home.to_path_buf(),
    }
}

/// Where the marker goes for this new home.
pub fn path_for(os: &dyn Os, new_home: &Path) -> PathBuf {
    real_home(os, new_home).join(FILE_NAME)
}

pub fn write(os: &dyn Os, new_home: &Path, f: &Fields<'_>) -> Result<PathBuf, String> {
    let text = render(f)?;
    let path = path_for(os, new_home);
    os.write_atomic(&path, text.as_bytes(), 0o600)?;
    Ok(path)
}

/// Is there a marker of ours at this home (any version)? Used by the
/// preflight to answer "already done" when the journal is gone.
pub fn present(os: &dyn Os, new_home: &Path) -> bool {
    let path = path_for(os, new_home);
    if os.kind(&path) != Kind::File {
        return false;
    }
    let Ok(bytes) = os.read(&path) else { return false };
    if bytes.len() > MAX_BYTES {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .is_some_and(|v| v.get("marker").and_then(|m| m.as_str()) == Some(MARKER))
}
