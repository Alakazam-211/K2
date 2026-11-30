//! A build without the handover (every brand but k2): the same command
//! names, so the app's command list is one list, and none of the
//! handover's code. Everything answers "not in this build"; the app is
//! always in its normal mode here; it carries nothing of the switch to K5.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootMode {
    Normal,
    Moved,
    Pending,
}

pub fn boot_mode() -> BootMode {
    BootMode::Normal
}

pub fn headless_mode(_args: &[String]) -> Option<i32> {
    None
}

const OFF: &str = "not in this build";

#[derive(Debug, Clone, Serialize)]
pub struct Normal {
    mode: &'static str,
}

#[tauri::command]
pub async fn k5_handover_send_app_set(hosts: Vec<serde_json::Value>) -> Result<(), String> {
    let _ = hosts;
    Err(OFF.into())
}

#[tauri::command]
pub async fn k5_bridge_status() -> Result<Normal, String> {
    Ok(Normal { mode: "normal" })
}

#[tauri::command]
pub async fn k5_bridge_restore(password: Option<String>, second_confirm: Option<bool>) -> Result<(), String> {
    let _ = (password, second_confirm);
    Err(OFF.into())
}

#[tauri::command]
pub fn k5_bridge_restore_cancel() {}

#[tauri::command]
pub async fn k5_bridge_move_back(password: Option<String>) -> Result<(), String> {
    let _ = password;
    Err(OFF.into())
}

#[tauri::command]
pub async fn k5_bridge_cleanup() -> Result<(), String> {
    Err(OFF.into())
}

#[tauri::command]
pub fn k5_bridge_open_k5() -> Result<(), String> {
    Err(OFF.into())
}

#[tauri::command]
pub fn k5_bridge_has_touch_id() -> bool {
    false
}
