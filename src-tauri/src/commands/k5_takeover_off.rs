//! A build without the takeover (every brand but k5, and k5 on Windows):
//! the takeover's command names, so the app's command list is one list,
//! and none of its code. Each answers "not in this build".

const OFF: &str = "not in this build";

#[tauri::command]
pub async fn k5_takeover_start(_password: Option<String>) -> Result<(), String> {
    Err(OFF.into())
}

#[tauri::command]
pub fn k5_takeover_trash() -> Result<Option<String>, String> {
    Ok(None)
}

#[tauri::command]
pub fn k5_switch_wait(_since: u64) -> Result<(), String> {
    Err(OFF.into())
}

#[tauri::command]
pub fn k5_takeover_status() -> Result<(), String> {
    Err(OFF.into())
}

#[tauri::command]
pub fn k5_home_waiting() -> bool {
    false
}

#[tauri::command]
pub fn k5_switch_unfinished() -> bool {
    false
}

#[tauri::command]
pub fn k5_home_choose(_choice: String) -> Result<(), String> {
    Err(OFF.into())
}

/// No switch in this build: never a card for the system command links.
#[tauri::command]
pub fn k5_system_cli_link_offer() -> Option<()> {
    None
}

#[tauri::command]
pub async fn k5_system_cli_link_answer(_repoint: bool) -> Result<(), String> {
    Err(OFF.into())
}

/// No takeover in this build: nothing to recover at launch.
pub fn recover_at_launch() {}

/// `--check-switch-parts` (the release's check of a built app): no switch
/// in this build, so `off`, exit 3.
pub fn switch_parts_output(args: &[String]) -> Option<(String, i32)> {
    args.iter().skip(1).any(|a| a == "--check-switch-parts").then(|| ("off\tthe switch is not in this build".to_string(), 3))
}
