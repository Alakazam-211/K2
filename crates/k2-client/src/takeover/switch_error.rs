//! Why the last switch from K2 didn't finish, in a file (0.47.2).
//!
//! K5 opened from Finder has no terminal: its stderr goes nowhere and its
//! screen shows fixed text, so 0.47.1's rollbacks left no readable reason.
//! The app writes the failed step and its error here too, in K5's support
//! folder (the journal folder, `~/Library/Application Support/dev.k5.app`
//! on a Mac), `0600`, replaced whole by each failure. Step names and the
//! engine's error text only (paths and reasons, as the screen's callout
//! and the log show them); never a secret or a value read from the vault.

use std::path::{Path, PathBuf};

use super::Outcome;

/// The file's name in K5's support folder.
pub const FILE: &str = "last-switch-error.json";

/// What one failure records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchError {
    /// `refused`, `rolled-back`, `rollback-incomplete`, `error`.
    pub outcome: &'static str,
    /// The step that failed, when the engine names one.
    pub step: Option<String>,
    pub error: String,
    /// What the undo couldn't put back (`rollback-incomplete`).
    pub undo_errors: Vec<String>,
}

impl SwitchError {
    /// The record for an engine outcome; `None` when nothing failed (done,
    /// already done, nothing to take over).
    pub fn from_outcome(o: &Outcome) -> Option<Self> {
        Some(match o {
            Outcome::Done(_) | Outcome::AlreadyDone | Outcome::NothingToTakeOver(_) => return None,
            Outcome::Refused(why) => SwitchError { outcome: "refused", step: Some("preflight".into()), error: why.clone(), undo_errors: Vec::new() },
            Outcome::RolledBack { step, why } => SwitchError { outcome: "rolled-back", step: Some(step.clone()), error: why.clone(), undo_errors: Vec::new() },
            Outcome::RollbackIncomplete { step, why, undo_errors } => {
                SwitchError { outcome: "rollback-incomplete", step: Some(step.clone()), error: why.clone(), undo_errors: undo_errors.clone() }
            }
            Outcome::Killed(step) => SwitchError { outcome: "rollback-incomplete", step: Some(step.clone()), error: format!("stopped after {step}"), undo_errors: Vec::new() },
        })
    }

    /// A failure before the engine ran (this app's parts, the home).
    pub fn before_the_engine(error: &str) -> Self {
        SwitchError { outcome: "error", step: None, error: error.to_string(), undo_errors: Vec::new() }
    }

    /// The file's JSON: `at` (unix seconds) and `version` (this app's).
    pub fn to_json(&self, version: &str, at: u64) -> serde_json::Value {
        serde_json::json!({
            "v": 1,
            "at": at,
            "version": version,
            "outcome": self.outcome,
            "step": self.step,
            "error": self.error,
            "undoErrors": self.undo_errors,
        })
    }
}

/// Write `e` to [`FILE`] in `dir` (made `0700` when missing): `0600`,
/// written beside and renamed over, never through a link. Answers the path.
#[cfg(unix)]
pub fn write_in(dir: &Path, e: &SwitchError, version: &str, at: u64) -> Result<PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if std::fs::symlink_metadata(dir).is_err() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|err| format!("make {}: {err}", dir.display()))?;
    }
    let path = dir.join(FILE);
    let tmp = dir.join(format!(".{FILE}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let body = format!("{}\n", serde_json::to_string_pretty(&e.to_json(version, at)).map_err(|err| err.to_string())?);
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &path)
    })();
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {err}", path.display()));
    }
    Ok(path)
}

/// [`write_in`] K5's support folder for the user record's home (the
/// journal folder, as the engine names it).
#[cfg(unix)]
pub fn write(e: &SwitchError, version: &str) -> Result<PathBuf, String> {
    let home = crate::k5_bridge::real_home::real_user_home().ok_or("this user has no home in the user record")?;
    let dir = crate::k5_bridge::handoff::journal_dir(&home).ok_or("the switch's support folder can't be named")?;
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    write_in(&dir, e, version, at)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn dir() -> PathBuf {
        std::env::temp_dir().join(format!("k5-switch-error-{}", uuid::Uuid::new_v4())).join("dev.k5.app")
    }

    /// 0.47.1's rollback, as the field saw it: the step and its error land
    /// in the support folder, 0600, the folder made 0700.
    #[test]
    fn a_rollback_is_written_to_the_support_folder() {
        let d = dir();
        let o = Outcome::RolledBack { step: "receive-handover".into(), why: "start /Applications/K5.app/Contents/MacOS/k2/Contents/Helpers/K5 Handover.app/Contents/MacOS/k5-handover: No such file or directory".into() };
        let e = SwitchError::from_outcome(&o).expect("a rollback is a failure");
        let path = write_in(&d, &e, "0.47.2", 1_700_000_000).expect("written");
        assert_eq!(path, d.join(FILE));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["outcome"], "rolled-back");
        assert_eq!(v["step"], "receive-handover");
        assert!(v["error"].as_str().unwrap().contains("k5-handover: No such file"), "{v}");
        assert_eq!(v["version"], "0.47.2");
        assert_eq!(v["at"], 1_700_000_000u64);
        // The next failure replaces it whole.
        let e2 = SwitchError::from_outcome(&Outcome::RollbackIncomplete { step: "start-new".into(), why: "no answer".into(), undo_errors: vec!["remove x: busy".into()] }).unwrap();
        write_in(&d, &e2, "0.47.2", 1_700_000_001).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((v["outcome"].as_str(), v["step"].as_str()), (Some("rollback-incomplete"), Some("start-new")));
        assert_eq!(v["undoErrors"], serde_json::json!(["remove x: busy"]));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from(FILE)], "no temp file left");
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }

    /// Only failures are recorded; the fields are the outcome's own.
    #[test]
    fn only_failures_make_a_record() {
        assert_eq!(SwitchError::from_outcome(&Outcome::Done(vec!["n".into()])), None);
        assert_eq!(SwitchError::from_outcome(&Outcome::AlreadyDone), None);
        assert_eq!(SwitchError::from_outcome(&Outcome::NothingToTakeOver("fresh".into())), None);
        let r = SwitchError::from_outcome(&Outcome::Refused("k2-too-old: K2 is 0.46.19".into())).unwrap();
        assert_eq!((r.outcome, r.step.as_deref(), r.error.as_str()), ("refused", Some("preflight"), "k2-too-old: K2 is 0.46.19"));
        let k = SwitchError::from_outcome(&Outcome::Killed("stop-old".into())).unwrap();
        assert_eq!((k.outcome, k.step.as_deref()), ("rollback-incomplete", Some("stop-old")));
        let b = SwitchError::before_the_engine("this app's daemon isn't beside it");
        assert_eq!((b.outcome, b.step.as_deref()), ("error", None));
        let keys: Vec<String> = b.to_json("0.47.2", 1).as_object().unwrap().keys().cloned().collect();
        let mut want = vec!["v", "at", "version", "outcome", "step", "error", "undoErrors"];
        want.sort();
        let mut keys = keys;
        keys.sort();
        assert_eq!(keys, want, "names only: no other field");
    }

    /// A link at the file's name is never written through.
    #[test]
    fn a_link_at_the_name_is_replaced_not_followed() {
        let d = dir();
        std::fs::create_dir_all(&d).unwrap();
        let elsewhere = d.parent().unwrap().join("elsewhere.json");
        std::fs::write(&elsewhere, "keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, d.join(FILE)).unwrap();
        write_in(&d, &SwitchError::before_the_engine("x"), "0.47.2", 1).unwrap();
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep");
        assert!(!std::fs::symlink_metadata(d.join(FILE)).unwrap().file_type().is_symlink());
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }
}
