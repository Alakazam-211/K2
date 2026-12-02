//! Has this computer's home moved to K5? Decided from facts, never from a
//! file alone (Steward L3 review, M1 and M3).
//!
//! K2 counts the home as K5's only when all of these hold:
//! 1. `~/.k2` (in the user record's home) is a link whose target is the
//!    real `~/.k5` folder (what K5's home move leaves);
//! 2. that folder is a real folder, owned by this user and not writable by
//!    the group or others;
//! 3. K5's marker is there, read without following a link (a regular file,
//!    at most 4096 bytes);
//! 4. the marker's owner program meets K5's daemon requirement (Developer
//!    ID, `dev.k5.app.daemon`; where there are no code signatures, a
//!    regular executable carrying the k5 brand mark).
//!
//! Then K2 starts nothing and steps out of its supervisor ([`Home::Moved`]).
//!
//! When `~/.k2` leads into `~/.k5` (or is missing beside a `~/.k5` folder)
//! but the rest doesn't hold, K2 can't run there either: that is K5's
//! folder, not K2's. It starts nothing for now, without touching its
//! supervisor, and the app shows the "interrupted" screen
//! ([`Home::Unconfirmed`]). Nothing here ever links, moves or adopts a
//! folder: only K5's takeover moves the home.
//!
//! Everything else is K2's own home ([`Home::Normal`]): a real `~/.k2`
//! folder (a marker inside it is ignored), a `~/.k2` that leads anywhere
//! else (a person's own link to another disk), or no home yet.

use std::path::{Path, PathBuf};

use super::peer::{brand_mark_in, developer_id_requirement, CodeCheck, K5_DAEMON_ID, K5_MARK};
use crate::takeover_marker::{read_marker_at, Marker, MARKER_FILE};

/// What the home is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Home {
    /// K2's own (or none yet). `note` says what was ignored, if anything.
    Normal { note: Option<String> },
    /// Moved to K5, and the facts agree.
    Moved { marker: Marker },
    /// K5's folder, but the facts don't agree: start nothing, change nothing.
    Unconfirmed { why: String },
}

fn note(s: String) -> Home {
    Home::Normal { note: Some(s) }
}

/// Whether `dir` is a real folder owned by `uid` that only its owner can
/// write.
#[cfg(unix)]
pub(super) fn private_folder(dir: &Path, uid: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(dir).map_err(|e| format!("{} ({e})", dir.display()))?;
    if m.file_type().is_symlink() || !m.is_dir() {
        return Err(format!("{} isn't a real folder", dir.display()));
    }
    if m.uid() != uid {
        return Err(format!("{} belongs to uid {}", dir.display(), m.uid()));
    }
    if m.mode() & 0o022 != 0 {
        return Err(format!("{} can be written by others", dir.display()));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn private_folder(dir: &Path, _uid: u32) -> Result<(), String> {
    let m = std::fs::symlink_metadata(dir).map_err(|e| format!("{} ({e})", dir.display()))?;
    if m.file_type().is_symlink() || !m.is_dir() {
        return Err(format!("{} isn't a real folder", dir.display()));
    }
    // Owned by this user, no write for Everyone, Users or Authenticated
    // Users.
    #[cfg(windows)]
    super::win_acl::private_to_this_user(dir)?;
    Ok(())
}

/// The decision for a real home folder. `uid` is this user's.
pub fn decide(real_home: &Path, code: &dyn CodeCheck, uid: u32) -> Home {
    let k2 = crate::paths::k2_home_in(real_home);
    let k5 = crate::paths::k5_home_in(real_home);
    let k5_is_folder = std::fs::symlink_metadata(&k5).is_ok_and(|m| m.is_dir());
    let k2_meta = match std::fs::symlink_metadata(&k2) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if k5_is_folder {
                return Home::Unconfirmed { why: format!("{} is missing beside K5's {}", k2.display(), k5.display()) };
            }
            return Home::Normal { note: None };
        }
        Err(e) => return Home::Unconfirmed { why: format!("can't look at {} ({e})", k2.display()) },
    };
    if !k2_meta.file_type().is_symlink() {
        // A Move back that stopped between its steps with a new ~/.k2 made
        // meanwhile: K2's data is in ~/.k5 behind a link file, and this
        // ~/.k2 is not it (the Steward's S5). Never start on that stub.
        if k5_is_folder {
            if let Ok(links) = super::move_back::link_files(real_home) {
                if let Some(link) = links.first() {
                    return Home::Unconfirmed {
                        why: format!(
                            "{} is a new folder, but K2's data is in {} and {} links to it (a Move back stopped part-way)",
                            k2.display(),
                            k5.display(),
                            link.display()
                        ),
                    };
                }
            }
        }
        let ignored = k2.join(MARKER_FILE);
        return if std::fs::symlink_metadata(&ignored).is_ok() {
            note(format!("{} is in K2's own folder: ignored", ignored.display()))
        } else {
            Home::Normal { note: None }
        };
    }
    // ~/.k2 is a link: does it lead into the real ~/.k5?
    let into_k5 = match (std::fs::canonicalize(&k2), k5_is_folder.then(|| std::fs::canonicalize(&k5)).transpose()) {
        (Ok(a), Ok(Some(b))) => a == b,
        _ => false,
    };
    if !into_k5 {
        return Home::Normal { note: None };
    }
    if let Err(why) = private_folder(&k5, uid) {
        return Home::Unconfirmed { why };
    }
    let path: PathBuf = k5.join(MARKER_FILE);
    let marker = match read_marker_at(&path) {
        Ok(Some(m)) => m,
        Ok(None) => return Home::Unconfirmed { why: format!("{} leads into K5's folder, which has no marker", k2.display()) },
        Err(e) => return Home::Unconfirmed { why: format!("{}: {e}", path.display()) },
    };
    match code.satisfies(Path::new(&marker.owner_binary), &developer_id_requirement(K5_DAEMON_ID)) {
        Ok(true) => Home::Moved { marker },
        Ok(false) => Home::Unconfirmed { why: format!("the marker's owner {} isn't K5's daemon", marker.owner_binary) },
        Err(e) => Home::Unconfirmed { why: format!("the marker's owner can't be checked ({e})") },
    }
}

/// Where code signatures aren't checked (Linux, Windows): the owner must be
/// a regular, executable file carrying the k5 brand mark; on Linux also
/// root's, and writable by nobody else.
pub struct BrandMarkCheck;

impl CodeCheck for BrandMarkCheck {
    fn satisfies(&self, path: &Path, _requirement: &str) -> Result<bool, String> {
        let Ok(m) = std::fs::symlink_metadata(path) else { return Ok(false) };
        if !m.is_file() {
            return Ok(false);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if m.permissions().mode() & 0o111 == 0 {
                return Ok(false);
            }
        }
        // Linux: K5's packages install its daemon as root's; a program this
        // user could have written doesn't count (the Steward's SHOULD).
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            if m.uid() != 0 || m.mode() & 0o022 != 0 {
                return Ok(false);
            }
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Ok(brand_mark_in(&bytes).as_deref() == Some(K5_MARK))
    }
}

/// The check this system can make on the marker's owner.
pub fn code_check() -> &'static dyn CodeCheck {
    #[cfg(target_os = "macos")]
    {
        &super::mac::code::MacCode
    }
    #[cfg(not(target_os = "macos"))]
    {
        &BrandMarkCheck
    }
}

/// This process's user id (0 where there is none).
pub fn own_uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

#[cfg(test)]
#[path = "moved_tests.rs"]
mod tests;
