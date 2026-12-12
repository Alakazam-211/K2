//! Sew 0.11.7's additions to the upgrade machine, beside it: the note when
//! Sew's new units weren't written before its restart, and the run with the
//! core already at the pin and only the recording step to do. Also what a
//! refused restore says.

use super::*;

/// After a successful `engine sew upgrade` across a release whose units
/// changed ([`k2_root_proto::sew::units_change`]): `None` when the helper
/// rewrote them with the new binary before the swap (protocol 20,
/// `namespaces.sewunitsreconf`), so `sew upgrade`'s restart applied them;
/// else why not. Never a rollback: the new binary runs under the old units
/// too.
pub fn units_note(env: &Env, from: &str, to: &str, upgrade: &Value) -> Option<String> {
    if !k2_root_proto::sew::units_change(from, to) {
        return None;
    }
    let st = env.ops.helper_state();
    let served = st.usable(k2_root_proto::version::SEW_UNITS_RECONF_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/sewunitsreconf")).and_then(Value::as_bool) == Some(true);
    let later = concat!("Sew's new systemd units are not written yet; the old ones keep working, and ", cli_name!(), " hostchat reconfigure writes them");
    if !served {
        return Some(format!("{later} (this root helper is older than protocol {})", k2_root_proto::version::SEW_UNITS_RECONF_MIN_PROTOCOL));
    }
    match upgrade.get("unitsReconfigured") {
        Some(r) if sew_exit(r) == Some(0) => None,
        Some(r) if r.is_object() => Some(format!("{later} (sew install --reconfigure: {})", sew_message(r))),
        _ => Some(format!("{later} (the root helper did not say it rewrote them)")),
    }
}

/// What a `sew restore` that Sew refused or failed says (`said` = Sew's own
/// message). A backup made by a newer Sew (the one kept by the rollback with
/// `--accept-data-loss`, or one carried over from an updated server) is
/// refused as "bundle is from a newer Sew (schema …": name the way forward
/// instead of an exit code.
pub(super) fn restore_failed_words(exit: i64, said: &str, on_box: Option<&str>) -> String {
    if !said.contains("is from a newer Sew") {
        return format!("sew restore: exit {exit}: {said}");
    }
    let runs = on_box.map(|v| format!(" ({v})")).unwrap_or_default();
    let first = if on_box == Some(pinned().version) {
        format!("update {PRODUCT_NAME} on this server, then chat ({CLI_NAME} hostchat upgrade)")
    } else {
        format!("update chat first ({CLI_NAME} hostchat upgrade)")
    };
    format!(
        "this backup was made by a newer Sew than the one on this server{runs}, so it can't be restored here yet: {first}, \
         then restore it again. Sew said: {said}"
    )
}

/// `recording` in a rollback's answer when the recorder is left on the newer
/// release (absent when nothing is left behind).
pub const RECORDING_NEEDS_OLD_RELEASE: &str = "needs_old_release";

/// A rollback's answer where the recorder is installed: `sew upgrade
/// --rollback` puts back Sew and its voice engine, not the recorder and
/// transcriber, and the root helper stages only the pin's, so they stay on
/// the newer release and `sew doctor` flags them. Said in `recorderNote` and
/// as a warning (both rollbacks print warnings), never a failed rollback.
pub(super) fn with_recorder_note(env: &Env, mut body: Value) -> Value {
    let rec = crate::sew::recording::load(env);
    if !rec.installed {
        return body;
    }
    let to = body["version"].as_str().map(str::to_string);
    if rec.recorder_version.is_some() && rec.recorder_version == to {
        return body;
    }
    let from = rec.recorder_version.map(|v| format!("Sew {v}'s")).unwrap_or_else(|| "the newer release's".into());
    let note = format!(
        "Recording stays on {from} recorder and transcriber: the rollback put back Sew and its voice engine, not them, \
         so sew doctor flags recording.recorder and recording.transcriber until they are put back with the old release's \
         recorder and transcriber files (a later {PRODUCT_NAME} update does that; until then {CLI_NAME} hostchat upgrade clears it)"
    );
    match body["warnings"].as_array_mut() {
        Some(w) => w.push(json!(note)),
        None => body["warnings"] = json!([note]),
    }
    body["recorderNote"] = json!(note);
    // For automation: ok means the rollback did what it can, not that all is healthy.
    body["recording"] = json!(RECORDING_NEEDS_OLD_RELEASE);
    body
}

/// The core is already the pin but the recording step isn't done (Sew
/// 0.11.7's speech model): only that step, with the upgrade's full wait for
/// no live recording; the row's status stays as it was.
pub(super) fn recording_only_machine(env: &Env, to: &str) -> Value {
    upgrade_note(env, Some("recording"), None);
    let result = match crate::sew::recording::after_upgrade(env) {
        Ok(note) => {
            if let Some(n) = note {
                k2_core::log_debug!("[sew] recording step at {to}: {n}");
            }
            "done"
        }
        Err(why) => {
            save_enable(env, |r| r.last_error = Some(format!("Sew is at {to}, but {why}")));
            "recording_deferred"
        }
    };
    let _ = helper(env, &["unstage"], None);
    upgrade_note(env, None, Some(result));
    store::load().and_then(|r| r.upgrade_progress).unwrap_or_default()
}

