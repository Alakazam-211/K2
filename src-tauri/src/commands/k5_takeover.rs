//! K5's app side of the takeover (brand k5 only; PRD 6.9, runbook 4.3).
//!
//! - [`k5_takeover_start`]: runs the takeover engine (`k2_client::takeover`)
//!   off the main thread and answers its outcome. On a Linux desktop it is
//!   the person's click in K5 after the AppImage download (E2). On a Mac it
//!   runs once K2 0.46.20 armed the handover and opened K5, with the
//!   receiver's two steps on `K5 Handover.app`; with K2 not armed it
//!   changes nothing and says to finish the switch in K2 (PRD 4.3).
//! - [`k5_takeover_trash`]: a later launch on a Mac moves K2.app to the
//!   Trash once K5's daemon removed K2's copies (the import record's
//!   `k2Copies` is `removed`).

use std::path::PathBuf;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverAnswer {
    /// `done`, `nothing`, `already`, `refused`, `rolled-back`,
    /// `rollback-incomplete`.
    pub outcome: &'static str,
    /// For the screen's callout (6d) and the log; never secret.
    pub detail: String,
}

fn answer(o: &k2_client::takeover::Outcome) -> TakeoverAnswer {
    use k2_client::takeover::Outcome as O;
    let (outcome, detail) = match o {
        O::Done(notes) => ("done", notes.join("; ")),
        O::NothingToTakeOver(why) => ("nothing", why.clone()),
        O::AlreadyDone => ("already", String::new()),
        O::Refused(why) => ("refused", why.clone()),
        O::RolledBack { step, why } => ("rolled-back", format!("{step}: {why}")),
        O::RollbackIncomplete { step, why, undo_errors } => ("rollback-incomplete", format!("{step}: {why}; not undone: {}", undo_errors.join("; "))),
        O::Killed(step) => ("rollback-incomplete", format!("stopped after {step}")),
    };
    TakeoverAnswer { outcome, detail }
}

/// This app's own programs: the app, its daemon, its command.
fn this_install() -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let daemon = k2_client::daemon_lifecycle::bundled_daemon_path(&exe).ok_or("this app's daemon isn't beside it")?;
    if k2_client::daemon_lifecycle::is_transient_exe_location(&daemon) {
        return Err("this app runs from a temporary place; install it first".into());
    }
    let cli = k2_client::cli_install::packaged_cli_for_exe(&exe, k2_client::brand::CLI_NAME).ok_or("this app's command isn't beside it")?;
    Ok((exe, daemon, cli))
}

#[cfg(target_os = "linux")]
fn start_blocking() -> Result<TakeoverAnswer, String> {
    let (app, daemon, cli) = this_install()?;
    // An AppImage's mount (`/tmp/.mount_*`) goes away with the app: K5's
    // daemon unit must name a program that stays.
    if daemon.starts_with("/tmp") {
        return Err("this app's daemon is inside the AppImage's temporary mount; it must be installed first".into());
    }
    let ctx = k2_client::takeover::entry::FirstLaunch { this_app: &app, this_daemon: &daemon, this_cli: &cli, version: env!("CARGO_PKG_VERSION") };
    let unit = format!("{}-daemon.service", k2_client::brand::machine::UNIT_PREFIX);
    Ok(answer(&k2_client::takeover::entry::run_on_linux(&ctx, &unit).outcome))
}

#[cfg(target_os = "macos")]
fn start_blocking() -> Result<TakeoverAnswer, String> {
    let (app, daemon, cli) = this_install()?;
    let ctx = k2_client::takeover::entry::FirstLaunch { this_app: &app, this_daemon: &daemon, this_cli: &cli, version: env!("CARGO_PKG_VERSION") };
    // PRD 4.3: only once K2 0.46.20 has armed the handover (its socket is
    // there, in the user record's home); else the person finishes it in K2.
    let home = k2_client::k5_bridge::real_home::real_user_home().ok_or("this user has no home in the user record")?;
    if std::fs::symlink_metadata(k2_client::k5_bridge::receive::socket_in(&home)).is_err() {
        return Ok(TakeoverAnswer { outcome: "nothing", detail: "Finish the switch in K2: open K2, then Download K5. It uses this copy.".into() });
    }
    // The receiver's two steps on K5 Handover.app (the receiver lane).
    Ok(answer(&k2_client::takeover::entry::run_on_mac_with_handover(&ctx).outcome))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn start_blocking() -> Result<TakeoverAnswer, String> {
    let _ = this_install;
    Err("the takeover runs on macOS and Linux".to_string())
}

/// The click (Linux AppImage, E2).
#[tauri::command]
pub async fn k5_takeover_start() -> Result<TakeoverAnswer, String> {
    tauri::async_runtime::spawn_blocking(start_blocking).await.map_err(|e| e.to_string())?
}

#[cfg(target_os = "macos")]
fn trash_now() -> Result<Option<String>, String> {
    let (app, daemon, cli) = this_install()?;
    let ctx = k2_client::takeover::entry::FirstLaunch { this_app: &app, this_daemon: &daemon, this_cli: &cli, version: env!("CARGO_PKG_VERSION") };
    match k2_client::takeover::entry::trash_when_retired(&ctx) {
        None => Ok(None),
        Some(r) => r.map(Some),
    }
}

#[cfg(not(target_os = "macos"))]
fn trash_now() -> Result<Option<String>, String> {
    Ok(None)
}

/// A later launch on a Mac: K2.app to the Trash once both retire modes ran.
#[tauri::command]
pub fn k5_takeover_trash() -> Result<Option<String>, String> {
    trash_now()
}
