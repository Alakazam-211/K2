//! A build without the handover (every brand but k2): the K5 download's
//! command names, so the app's command list is one list, and none of its
//! code. Each answers "not in this build".

use serde::Serialize;

const OFF: &str = "not in this build";

#[derive(Debug, Clone, Serialize)]
pub struct Off {
    code: &'static str,
    detail: &'static str,
}

fn off() -> Off {
    Off { code: "not-in-this-build", detail: OFF }
}

#[tauri::command]
pub async fn k5_download_start() -> Result<(), Off> {
    Err(off())
}

#[tauri::command]
pub fn k5_download_cancel() {}

#[tauri::command]
pub fn k5_download_launch() -> Result<(), String> {
    Err(OFF.into())
}

#[tauri::command]
pub async fn k5_package_command() -> Result<Option<String>, String> {
    Ok(None)
}

#[tauri::command]
pub fn k5_bridge_k2_in_trash() -> bool {
    false
}
