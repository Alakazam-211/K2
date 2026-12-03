//! "A switch to K5 is under way": the pending flag, and the check K2's
//! daemon, app and command line run first (PRD 11.2, v2.1 V2).
//!
//! The flag is `takeover-pending.json` at the top of the real home's K2
//! folder (`<home>/.k2`; after the home move the same file in `<home>/.k5`,
//! still reached through the `~/.k2` link). K5 writes it at the end of its
//! preflight, before anything changes, and removes it at the commit or
//! when an undo completes. Its format (written by K5, read here):
//! `{"marker":"k5-takeover-pending","v":1,"startedAt":<unix s>,
//! "by":"dev.k5.app","journal":"<absolute path>"}`, mode 0600, at most 4096
//! bytes.
//!
//! **Fail closed.** Anything at that name counts as pending: a file that
//! doesn't parse, a file too large, a link, a folder, a name that can't be
//! looked up for any reason but "not there". The record is read only for
//! what the screen shows; the decision never needs it. The way out is
//! Restore, decided from facts (`restore`), never "ignore it".
//!
//! **The environment is ignored.** The home is the user record's
//! ([`super::real_home`]); `HOME`, `K2_HOME`, `K2_ALLOW_MULTI_DAEMON`,
//! `K2_HANDOFF_FD` and every other variable change nothing here.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The flag's file name.
pub const PENDING_FILE: &str = "takeover-pending.json";
/// The `marker` key's value.
pub const PENDING_MARKER: &str = "k5-takeover-pending";
/// The largest flag read for the screen.
pub const MAX_BYTES: u64 = 4096;

/// The flag's record (K5 writes it; for the screen and for K5's own
/// journal lookup only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRecord {
    pub marker: String,
    pub v: u64,
    #[serde(default)]
    pub started_at: Option<u64>,
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub journal: Option<String>,
}

/// What the check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    /// No flag in either place.
    No,
    /// A switch is pending. `record` is the parsed flag when it parsed;
    /// `why` says what was odd about it when it didn't.
    Yes { path: PathBuf, record: Option<PendingRecord>, why: Option<String> },
}

impl Pending {
    pub fn is_pending(&self) -> bool {
        matches!(self, Pending::Yes { .. })
    }
}

/// The two places the flag can be, for a real home folder.
pub fn flag_paths(real_home: &Path) -> [PathBuf; 2] {
    [crate::paths::k2_home_in(real_home).join(PENDING_FILE), crate::paths::k5_home_in(real_home).join(PENDING_FILE)]
}

/// Whether anything is at `path`, failing closed: `Ok(false)` only for
/// "not there" (or a parent that isn't a folder).
fn something_at(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) if e.raw_os_error() == Some(libc::ENOTDIR) => Ok(false),
        Err(e) => Err(format!("can't look at {}: {e}", path.display())),
    }
}

/// The check over a real home folder.
pub fn pending_in(real_home: &Path) -> Pending {
    for path in flag_paths(real_home) {
        match something_at(&path) {
            Ok(false) => continue,
            Ok(true) => {
                let (record, why) = read_record(&path);
                return Pending::Yes { path, record, why };
            }
            Err(why) => return Pending::Yes { path, record: None, why: Some(why) },
        }
    }
    Pending::No
}

/// The check for this process: the user record's home. With no record for
/// this user there is no switch to wait for (see `real_home`).
pub fn pending_for_this_user() -> Pending {
    match super::real_home::real_user_home() {
        Some(home) => pending_in(&home),
        None => Pending::No,
    }
}

fn read_record(path: &Path) -> (Option<PendingRecord>, Option<String>) {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => return (None, Some(format!("unreadable ({e})"))),
    };
    if !meta.is_file() {
        return (None, Some("not a plain file".into()));
    }
    if meta.len() > MAX_BYTES {
        return (None, Some(format!("{} bytes, more than {MAX_BYTES}", meta.len())));
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return (None, Some(format!("unreadable ({e})"))),
    };
    match serde_json::from_slice::<PendingRecord>(&bytes) {
        Ok(r) if r.marker == PENDING_MARKER && r.v >= 1 => (Some(r), None),
        Ok(_) => (None, Some(format!("its \"marker\" is not \"{PENDING_MARKER}\""))),
        Err(e) => (None, Some(format!("not a pending record ({e})"))),
    }
}

/// What K2 does first, before anything else (the daemon's `main`, the
/// app's start, the command line's daemon verbs).
#[cfg(k2_bridge_serve)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstCheck {
    /// Go on.
    Go,
    /// A switch to K5 is pending: start nothing (exit 77 / the app's
    /// "interrupted" screen).
    Pending(Pending),
    /// The home moved to K5 and the facts agree (`moved`): start nothing,
    /// step out of the supervisor (exit 77 / "K2 has moved to K5").
    MovedToK5(crate::takeover_marker::Marker),
    /// K5's folder, but the facts don't agree: start nothing, change
    /// nothing (exit 77 without leaving the supervisor / the "interrupted"
    /// screen).
    Unconfirmed(String),
}

#[cfg(k2_bridge_serve)]
impl FirstCheck {
    pub fn stops(&self) -> bool {
        !matches!(self, FirstCheck::Go)
    }

    /// The one line to print or log.
    pub fn line(&self) -> Option<String> {
        match self {
            FirstCheck::Go => None,
            FirstCheck::Pending(Pending::Yes { path, why, .. }) => Some(format!(
                "[k5-switch] a switch to K5 is under way ({}{}): starting nothing. Open K5 to finish or undo it.",
                path.display(),
                why.as_deref().map(|w| format!("; {w}")).unwrap_or_default()
            )),
            FirstCheck::Pending(Pending::No) => None,
            FirstCheck::MovedToK5(m) => Some(format!(
                "[k5-switch] this computer runs K5 now (owner {}, moved by {}): starting nothing",
                m.owner_binary,
                m.by_version.as_deref().unwrap_or("an unknown version")
            )),
            FirstCheck::Unconfirmed(why) => Some(format!("[k5-switch] this home is K5's folder, but {why}: starting nothing. Open K5.")),
        }
    }
}

/// The first check over explicit inputs: the pending flag, then whether
/// the home moved to K5 (`moved::decide`), both in the user record's home.
/// No environment variable takes part.
#[cfg(k2_bridge_serve)]
pub fn first_check_in(real_home: Option<&Path>, code: &dyn super::peer::CodeCheck, uid: u32) -> FirstCheck {
    let Some(home) = real_home else { return FirstCheck::Go };
    let p = pending_in(home);
    if p.is_pending() {
        return FirstCheck::Pending(p);
    }
    match super::moved::decide(home, code, uid) {
        super::moved::Home::Normal { .. } => FirstCheck::Go,
        super::moved::Home::Moved { marker } => FirstCheck::MovedToK5(marker),
        super::moved::Home::Unconfirmed { why } => FirstCheck::Unconfirmed(why),
    }
}

/// [`first_check_in`] for this process.
#[cfg(k2_bridge_serve)]
pub fn first_check() -> FirstCheck {
    let home = super::real_home::real_user_home();
    first_check_in(home.as_deref(), super::moved::code_check(), super::moved::own_uid())
}

#[cfg(all(test, k2_bridge_serve))]
#[path = "pending_tests.rs"]
mod tests;
