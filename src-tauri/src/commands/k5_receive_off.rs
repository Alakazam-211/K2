//! A build that doesn't receive the handover (every brand but k5): the
//! same command name, nothing of the switch.

/// No record in this build.
#[tauri::command]
pub fn k5_import_record() -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({ "none": { "k2Home": false, "switchRan": false } }))
}
