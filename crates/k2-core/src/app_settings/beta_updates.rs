//! "Get beta updates" (`betaUpdates`, `k2_client::update_channel`): the
//! `AppSettings::beta_updates` field (`Option<bool>`: None until a person
//! sets it, so a full save never writes the build's default; Owner or
//! Admin, `settings_routes`; brand k5 only, every other brand reads its
//! stable feed whatever it says), its write check, and the one-time pass
//! that keeps someone who installed a test release on test releases.
//! Tests: `tests/beta_updates_tests.rs`.
//!
//! An rc build reads an unset `betaUpdates` as on. Once its release
//! reaches them (a release build reads unset as off) they would drop off
//! the beta channel without having turned it off. So a daemon running an
//! rc writes `betaUpdates: true` once, when the file doesn't say; a
//! person's off (the key present) is never touched, and a release build
//! writes nothing.

use std::fs;

use super::{settings_file, settings_lock, write_settings_file};

/// What [`apply_beta_updates_rc_default`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BetaUpdatesRcDefault {
    /// A release build: nothing.
    NotRc,
    /// No settings file yet (or one that isn't a JSON object): nothing
    /// written. The rc build's default already reads it as on, and a new
    /// server's own first-file pass must find no file.
    NoFile,
    /// The file says already (a person's choice, or this pass before).
    AlreadySet,
    /// Written `betaUpdates: true`.
    TurnedOn,
}

/// Daemon boot (`update_routes::boot`): on an rc build (`running`), write
/// `betaUpdates: true` when the settings file has no such key. Every other
/// key is left as it was. It never makes a file, so the new-server pass
/// that runs later still finds none.
pub fn apply_beta_updates_rc_default(running: &str) -> Result<BetaUpdatesRcDefault, String> {
    if !crate::update_channel::is_release_candidate(running) {
        return Ok(BetaUpdatesRcDefault::NotRc);
    }
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BetaUpdatesRcDefault::NoFile),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(BetaUpdatesRcDefault::NoFile);
    };
    if obj.contains_key(crate::update_channel::SETTING_KEY) {
        return Ok(BetaUpdatesRcDefault::AlreadySet);
    }
    obj.insert(crate::update_channel::SETTING_KEY.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(BetaUpdatesRcDefault::TurnedOn)
}

/// A settings write's `betaUpdates`: true or false only (an rc build's
/// default is the key's absence, never a stored null).
pub(super) fn check_partial(partial: &serde_json::Value) -> Result<(), String> {
    match partial.get(crate::update_channel::SETTING_KEY) {
        Some(v) if !v.is_boolean() => Err(format!("{} must be true or false (got {v})", crate::update_channel::SETTING_KEY)),
        _ => Ok(()),
    }
}
