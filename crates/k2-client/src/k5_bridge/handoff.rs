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
fn private_dir(dir: &Path, uid: u32) -> bool {
    super::moved::private_folder(dir, uid).is_ok()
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

impl State {
    /// The word in the file.
    pub fn word(self) -> &'static str {
        match self {
            State::Serving => "serving",
            State::Aborted => "aborted",
            State::Committed => "committed",
        }
    }
}

/// K5's side (PRD 12.3.7 MUSTs 1 and 4): make K5's journal folder when it
/// is missing (0700), then hold it to the reading rules K2 applies. A
/// folder of the wrong kind or owner, or one others can write, refuses
/// the takeover (a denial of service, never a leak): nothing is changed.
/// Found exactly as K2 finds it ([`journal_dir`]: the user record's home,
/// or the Local AppData known folder; never an environment variable).
#[cfg(unix)]
pub fn ensure_journal_dir(real_home: &Path, uid: u32) -> Result<PathBuf, String> {
    let dir = journal_dir(real_home).ok_or("no journal folder on this system")?;
    if std::fs::symlink_metadata(&dir).is_err() {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("make {}: {e}", parent.display()))?;
        }
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            // Made meanwhile: the checks below decide.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("make {}: {e}", dir.display())),
        }
    }
    if !private_dir(&dir, uid) {
        return Err(format!("{} is not a private folder of this user (a link, another owner, or writable by others)", dir.display()));
    }
    Ok(dir)
}

/// Write the handoff file in `dir` (K5's journal folder, already checked
/// by [`ensure_journal_dir`]): `state`, and `session_sha` when given
/// (otherwise the one already in the file is kept, or none). Atomic: a
/// temporary file in the same folder, flushed, renamed over the file, the
/// folder flushed; mode 0600. A link or another kind of file at the name
/// is replaced, never written through.
#[cfg(unix)]
pub fn write_state(dir: &Path, state: State, session_sha: Option<&str>) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join(HANDOFF_FILE);
    let keep = match read_at(&path, unsafe { libc::getuid() }) {
        Handoff::Present { session_sha, .. } => session_sha,
        _ => String::new(),
    };
    let sha = match session_sha {
        Some(s) if s.is_empty() || (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) => s.to_ascii_lowercase(),
        Some(_) => return Err("the session SHA-256 must be 64 hex digits".into()),
        None => keep,
    };
    let body = serde_json::json!({"v": 1, "session_sha": sha, "state": state.word()}).to_string();
    let tmp = dir.join(format!(".{HANDOFF_FILE}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &path)?;
        std::fs::File::open(dir)?.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", path.display()));
    }
    Ok(())
}

#[cfg(all(test, k2_bridge_serve))]
#[path = "handoff_tests.rs"]
mod tests;

/// K5's writer, read back by K2's reader (T66b's K5 half; the folder from
/// the user record, never `XDG_STATE_HOME` or `HOME`).
#[cfg(all(test, unix))]
mod writer_tests {
    use super::*;

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    fn fake_home() -> PathBuf {
        let d = std::env::temp_dir().join(format!("k5-handoff-w-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn k5_writes_what_k2_reads_in_the_same_folder() {
        let home = fake_home();
        let dir = ensure_journal_dir(&home, uid()).unwrap();
        assert_eq!(dir, journal_dir(&home).unwrap(), "the folder K2 reads");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        write_state(&dir, State::Serving, Some("")).unwrap();
        assert_eq!(read(&home, uid()), Handoff::Present { state: State::Serving, session_sha: String::new() });
        write_state(&dir, State::Serving, Some(SHA)).unwrap();
        // The state moves on; the session stays when none is given.
        write_state(&dir, State::Aborted, None).unwrap();
        assert_eq!(read(&home, uid()), Handoff::Present { state: State::Aborted, session_sha: SHA.into() });
        let p = dir.join(HANDOFF_FILE);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(write_state(&dir, State::Committed, Some("not-hex")).is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// A folder of the wrong kind or one others can write refuses the
    /// takeover; nothing is written.
    #[test]
    fn a_wrong_folder_refuses() {
        use std::os::unix::fs::PermissionsExt;
        let home = fake_home();
        let dir = journal_dir(&home).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(ensure_journal_dir(&home, uid()).is_err(), "writable by others");
        std::fs::remove_dir_all(&dir).unwrap();
        let elsewhere = home.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
        assert!(ensure_journal_dir(&home, uid()).is_err(), "a link");
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "nothing written through the link");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// MUST 4: the writer's folder is the user-record home's, whatever
    /// `XDG_STATE_HOME`, `HOME` or `LOCALAPPDATA` say: K5 resolves the home
    /// with `real_home::real_user_home` (env-proof, its own test) and this
    /// folder from it, as K2 does. The rule over the source: no variable is
    /// read in this file outside the tests.
    #[test]
    fn t66b_no_environment_variable_decides_the_folder() {
        let src = include_str!("handoff.rs");
        let code = src.split("#[cfg(all(test").next().unwrap();
        for v in ["env::var", "var_os", "\"XDG_STATE_HOME\"", "\"HOME\"", "\"LOCALAPPDATA\""] {
            assert!(!code.contains(v), "{v} in the handoff folder's code");
        }
    }
}
