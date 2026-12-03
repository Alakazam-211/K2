//! A build without the takeover (every brand but k5, and k5 on Windows):
//! the takeover's command names, so the app's command list is one list,
//! and none of its code. Each answers "not in this build".

const OFF: &str = "not in this build";

#[tauri::command]
pub async fn k5_takeover_start() -> Result<(), String> {
    Err(OFF.into())
}

#[tauri::command]
pub fn k5_takeover_trash() -> Result<Option<String>, String> {
    Ok(None)
}
