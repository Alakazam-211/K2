//! The handoff file (PRD 12.3.3, v2.4): a small, versioned file K5's
//! engine writes for K2 alone, saying how far its switch got:
//! `{"v":1,"session_sha":"<hex>","state":"serving"|"aborted"|"committed"}`.
//!
//! **It steers the wording only.** A process of this user can write it, so
//! no decision trusts it: Restore and Move back are decided from facts
//! (`restore`, `move_back`). The file only picks the words on the screen
//! ("K5 stopped mid-switch", with a second confirm) and can add a refusal
//! (Move back when it says `committed`), never take one away.
//!
//! **Where.** In K5's own journal folder (where its engine keeps its
//! progress record), in the user record's home, never from `HOME`,
//! `XDG_STATE_HOME` or any other variable:
//! - macOS: `~/Library/Application Support/dev.k5.app/`;
//! - Linux: `~/.local/state/dev.k5.app/`;
//! - Windows: `dev.k5.app\` under the Local AppData known folder.
//!
//! **How it is read.** The folder must be a real folder, this user's and
//! not writable by the group or others; the file is opened without
//! following a link, and must be a regular file of at most 4096 bytes,
//! this user's and not writable by the group or others. Anything else
//! counts as no handoff file.

use std::path::{Path, PathBuf};

use super::records::ServeRecord;

/// K5's journal folder's name (its bundle id).
pub const K5_JOURNAL_DIR: &str = "dev.k5.app";
/// The file's name.
pub const HANDOFF_FILE: &str = "k2-handoff.json";
/// The largest file read.
pub const MAX_BYTES: u64 = 4096;

/// What the file says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Serving,
    Aborted,
    Committed,
}

/// What K2 found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    /// No file, or one that fails the reading rules.
    Absent,
    /// A file that passed the rules but doesn't parse.
    Unreadable(String),
    /// A file K2 could read.
    Present { state: State, session_sha: String },
}

/// K5's journal folder for a real home folder (macOS, Linux).
#[cfg(unix)]
pub fn journal_dir(real_home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = real_home.join("Library").join("Application Support");
    #[cfg(not(target_os = "macos"))]
    let base = real_home.join(".local").join("state");
    Some(base.join(K5_JOURNAL_DIR))
}

/// Windows: the Local AppData known folder (`FOLDERID_LocalAppData`, read
/// with the known-folder call, not the environment).
#[cfg(windows)]
pub fn journal_dir(_real_home: &Path) -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(K5_JOURNAL_DIR))
}

/// The file's path for a real home folder.
pub fn handoff_path(real_home: &Path) -> Option<PathBuf> {
    journal_dir(real_home).map(|d| d.join(HANDOFF_FILE))
}

/// Whether `dir` is a real folder this user owns that only they can write.
#[cfg(unix)]
fn private_dir(dir: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink() && m.uid() == uid && m.mode() & 0o022 == 0)
}

#[cfg(not(unix))]
fn private_dir(dir: &Path, _uid: u32) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// Read the file for a real home folder; `uid` is this user's.
pub fn read(real_home: &Path, uid: u32) -> Handoff {
    let Some(path) = handoff_path(real_home) else { return Handoff::Absent };
    read_at(&path, uid)
}

/// Read the file at `path` by the rules above.
pub fn read_at(path: &Path, uid: u32) -> Handoff {
    use std::io::Read;
    let Some(dir) = path.parent() else { return Handoff::Absent };
    if !private_dir(dir, uid) {
        return Handoff::Absent;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Handoff::Absent;
    }
    let Ok(f) = opts.open(path) else { return Handoff::Absent };
    let Ok(meta) = f.metadata() else { return Handoff::Absent };
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Handoff::Absent;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != uid || meta.mode() & 0o022 != 0 {
            return Handoff::Absent;
        }
    }
    let mut bytes = Vec::with_capacity(MAX_BYTES as usize + 1);
    if f.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_BYTES {
        return Handoff::Absent;
    }
    parse(&bytes)
}

/// The format check on a file's bytes.
pub fn parse(bytes: &[u8]) -> Handoff {
    let bad = |why: &str| Handoff::Unreadable(why.to_string());
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else { return bad("not JSON") };
    let Some(obj) = value.as_object() else { return bad("not a JSON object") };
    if obj.get("v").and_then(|v| v.as_u64()) != Some(1) {
        return bad("its \"v\" is not 1");
    }
    let state = match obj.get("state").and_then(|s| s.as_str()) {
        Some("serving") => State::Serving,
        Some("aborted") => State::Aborted,
        Some("committed") => State::Committed,
        _ => return bad("its \"state\" is not serving, aborted or committed"),
    };
    let Some(sha) = obj.get("session_sha").and_then(|s| s.as_str()) else { return bad("no \"session_sha\"") };
    if !(sha.is_empty() || (sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))) {
        return bad("its \"session_sha\" is not a SHA-256 in hex");
    }
    Handoff::Present { state, session_sha: sha.to_ascii_lowercase() }
}

/// The words Restore's screen uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wording {
    /// "The switch to K5 was interrupted."
    Plain,
    /// "K5 stopped mid-switch", and Restore asks a second time ("K5 was
    /// still bringing things over when it stopped. Restore K2 anyway?").
    MidSwitch,
}

/// The wording from K2's serve record and the handoff file. "Serving" for
/// K2's own serve (the same session SHA-256), or for a serve K2 has no
/// readable record of, is mid-switch; a file for another serve counts as
/// unreadable (PRD 12.3.3).
pub fn wording(serve: &Result<Option<ServeRecord>, String>, handoff: &Handoff) -> Wording {
    let Handoff::Present { state: State::Serving, session_sha } = handoff else { return Wording::Plain };
    match serve {
        Ok(Some(r)) if !r.frozen_session_sha256.as_deref().unwrap_or("").eq_ignore_ascii_case(session_sha) => Wording::Plain,
        _ => Wording::MidSwitch,
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
