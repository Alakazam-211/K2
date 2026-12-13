//! The usage switches' defaults: "Show Antigravity limits", and the 0.47.5
//! one-time move to "one usage record per token by default"
//! (`usageSingleRecord`), beside [`super`]'s other one-time default passes.
//!
//! Why on: the daemon tests prove a woken pane's replayed snapshot, two
//! panes taking turns on one token, and a session that started before a
//! switch can't move the number; a real reset still reads 0; and a vendor
//! check that overlapped a switch is never stored (`usage_store_tests`,
//! `usage_live_single_tests`, `usage_refresh_tests`). Off = the old path
//! (the shared file plus the per-token row), still served and tested with
//! the switch off; it retires one release after this default ships (S7).
//! While `usageSingleRecordDefaultApplied` is true, nothing but a person
//! changes `usageSingleRecord` again, so an owner's off sticks.

use std::fs;

use super::{settings_file, settings_lock, write_settings_file};

/// "Show Antigravity limits" starts on (as T3 Code),
/// except on macOS: off there until a signed-in run on a real Mac shows that
/// agy never asks for the Keychain when K2 starts it.
pub fn default_antigravity_limits() -> bool {
    !cfg!(target_os = "macos")
}

/// The settings key that records the 0.47.5 one-usage-record pass.
pub const USAGE_SINGLE_RECORD_DEFAULT_KEY: &str = "usageSingleRecordDefaultApplied";

/// What [`apply_usage_single_record_default`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageSingleRecordDefault {
    /// No settings file (or one that isn't a JSON object): on by the
    /// default. Nothing written.
    NoFile,
    /// The pass ran before, or a person set the switch: nothing touched.
    AlreadyApplied,
    /// Stored on already (a person turned the preview on): marked.
    KeptOn,
    /// Never set, or stored off: turned on, once. Every save before 0.47.5
    /// wrote `usageSingleRecord: false` (the old default), and no audit
    /// line records a person's choice, so a stored off can't be told from
    /// "never touched".
    TurnedOn,
}

/// The 0.47.5 one-time move to "one usage record per token by default"
/// for a server that already has a settings file. Called at daemon boot,
/// before the setting is synced into the gate. A stored
/// `usageSingleRecord: false` is the old default written by a full save,
/// so it turns on, once; [`USAGE_SINGLE_RECORD_DEFAULT_KEY`] is written in
/// the same write, and while it is true this does nothing again, so a
/// later off from the owner sticks. Every other key is left as it was.
pub fn apply_usage_single_record_default() -> Result<UsageSingleRecordDefault, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(UsageSingleRecordDefault::NoFile),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(UsageSingleRecordDefault::NoFile);
    };
    if obj.get(USAGE_SINGLE_RECORD_DEFAULT_KEY) == Some(&serde_json::Value::Bool(true)) {
        return Ok(UsageSingleRecordDefault::AlreadyApplied);
    }
    let outcome = match obj.get("usageSingleRecord").and_then(serde_json::Value::as_bool) {
        Some(true) => UsageSingleRecordDefault::KeptOn,
        _ => UsageSingleRecordDefault::TurnedOn,
    };
    obj.insert("usageSingleRecord".to_string(), serde_json::Value::Bool(true));
    obj.insert(USAGE_SINGLE_RECORD_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(outcome)
}

/// A person who sets the switch in a settings write has chosen: the pass
/// never touches it again.
pub(super) fn mark_a_persons_choice(partial: &mut serde_json::Value) {
    if partial.get("usageSingleRecord").is_some() {
        if let Some(obj) = partial.as_object_mut() {
            obj.insert(USAGE_SINGLE_RECORD_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
        }
    }
}
