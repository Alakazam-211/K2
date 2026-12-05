//! K5's app side of what came over from K2 (brand k5; checklist C8, C9).
//!
//! - [`k5_import_record`]: K5's import record for the screens (the
//!   welcome, 6d, the "Came over from K2" card), names and counts only;
//!   with no record, PRD 4.3's facts (K2's home here, K2's version,
//!   whether a switch ever ran).
//!
//! The server list the renderer adds comes from this record, which K5
//! wrote from K2's proven bundle header (each server's exact origin, its
//! id, whether a sign-in came); the labels and usernames from K2's own
//! saved list when they could be read (display and sign-in name only).
//! Sign-ins stay in the keychain under each server's id, so each goes
//! only to the origin it came with.

use serde_json::{json, Value};

/// The record, or `{"none": <facts>}` when there is none.
#[tauri::command]
pub fn k5_import_record() -> Result<Value, String> {
    use k2_client::k5_bridge::import_record;
    let home = k2_client::k5_bridge::real_home::real_user_home().ok_or("this user has no home in the user record")?;
    // Before the home move the record sits in K2's home (it moves with it).
    for dir in [k2_client::paths::k5_home_in(&home), home.join(k2_client::k5_bridge::receive::k2::HOME_DIR)] {
        if let Some(rec) = import_record::read(&dir)? {
            // Rosson 12-05: when K2's old copies couldn't be removed, the
            // window says so plainly (`copiesNotice`).
            let notice = import_record::copies_notice(&rec);
            let mut v = serde_json::to_value(rec).map_err(|e| e.to_string())?;
            if let (Some(n), Some(o)) = (notice, v.as_object_mut()) {
                o.insert("copiesNotice".into(), n.into());
            }
            return Ok(v);
        }
    }
    let k2_app = std::path::Path::new("/Applications/K2.app");
    let facts = import_record::first_launch(&home, k2_app.is_dir().then_some(k2_app));
    Ok(json!({ "none": facts }))
}
