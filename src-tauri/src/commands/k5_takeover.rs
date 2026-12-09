//! K5's app side of the takeover (brand k5 only; PRD 6.9, runbook 4.3).
//!
//! - [`k5_takeover_start`]: runs the takeover engine (`k2_client::takeover`)
//!   off the main thread and answers its outcome. On a Linux desktop it is
//!   the person's click in K5 after the AppImage download (E2), confirmed
//!   with their login password (Rosson 12-05: the one prompt of a normal
//!   switch; `takeover::entry::confirmed`). On a Mac it
//!   runs once K2 0.46.20 armed the handover and opened K5, with the
//!   receiver's two steps on `K5 Handover.app`; with K2 not armed it
//!   changes nothing and says to finish the switch in K2 (PRD 4.3).
//! - [`k5_takeover_trash`]: a later launch on a Mac moves K2.app to the
//!   Trash once K5's daemon removed K2's copies (the import record's
//!   `k2Copies` is `removed`).

use std::path::PathBuf;

#[cfg(any(target_os = "linux", target_os = "macos"))]
use k2_client::takeover::switch_error::SwitchError;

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

/// What the person reads when this app can't name its own parts (the
/// scientist's ask, 0.47.1): what to do, then why (for the log and
/// support). Linux names the package to install instead
/// (k2_client::bundled_script).
#[cfg(not(target_os = "linux"))]
fn parts_missing(why: &str) -> String {
    format!("Get the latest {} from {} and try again. ({why})", k2_client::brand::PRODUCT_NAME, k2_client::brand::PUBLIC_SITE.trim_start_matches("https://"))
}

/// A Mac app's own parts: the bundle (`/Applications/K5.app`, never its
/// program: 0.47.1 passed `Contents/MacOS/k2`, so the handover helper's
/// path never existed and every switch rolled back), its daemon, its
/// command (the shell CLI's file, `cli/k2` in every brand:
/// k2_client::bundled_script; 0.47.0 looked for `cli/k5`, which no bundle
/// has). k2_client::takeover::entry::mac_parts_for_exe.
#[cfg(target_os = "macos")]
fn this_mac_parts() -> Result<k2_client::takeover::entry::MacParts, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if k2_client::daemon_lifecycle::is_transient_exe_location(&exe) {
        return Err("this app runs from a temporary place; install it first".into());
    }
    k2_client::takeover::entry::mac_parts_for_exe(&exe).map_err(|why| parts_missing(&why))
}

/// This app's own parts as the takeover takes them: the app (the bundle on
/// a Mac), its daemon, its command.
#[cfg(target_os = "macos")]
fn this_install() -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let p = this_mac_parts()?;
    Ok((p.app, p.daemon, p.cli))
}

/// Another Unix (no takeover there): the program, as before.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn this_install() -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let daemon = k2_client::daemon_lifecycle::bundled_daemon_path(&exe)
        .filter(|d| d.is_file())
        .ok_or_else(|| parts_missing("this app's daemon isn't beside it"))?;
    if k2_client::daemon_lifecycle::is_transient_exe_location(&daemon) {
        return Err("this app runs from a temporary place; install it first".into());
    }
    let cli = k2_client::bundled_script::bundled_script_for_exe(&exe).ok_or_else(|| parts_missing("this app's command isn't beside it"))?;
    Ok((exe, daemon, cli))
}

/// Linux: what the installed package put down (deb, rpm or Arch); an
/// AppImage is refused with what to do (k2_client::bundled_script).
#[cfg(target_os = "linux")]
fn this_install() -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let appimage_env = std::env::var_os("APPIMAGE").is_some();
    let found = k2_client::bundled_script::linux_install_for_exe(&exe, k2_client::brand::PRODUCT_NAME, appimage_env)?;
    Ok((exe, found.daemon, found.script))
}

/// The flag the release's check runs on a built app
/// (scripts/lib/bundled-script-check.sh, 0.47.1).
pub const SWITCH_PARTS_FLAG: &str = "--check-switch-parts";

/// `<app's program> --check-switch-parts`: this app's own parts, found the
/// way the switch finds them ([`this_install`]), one `<part>\t<path>` line
/// each, exit 0; or the reason, exit 1. `None` without the flag. Runs before
/// anything starts (as `--version`), reads only. On a Mac `app` is the
/// bundle and `helper` the handover helper's program at the path the
/// takeover derives from it, which must be there (0.47.2).
pub fn switch_parts_output(args: &[String]) -> Option<(String, i32)> {
    if !args.iter().skip(1).any(|a| a == SWITCH_PARTS_FLAG) {
        return None;
    }
    #[cfg(target_os = "macos")]
    let found = this_mac_parts().and_then(|p| {
        let helper = p.handover_helper().map_err(|why| parts_missing(&why))?;
        Ok(switch_parts_lines(&p.app, &p.daemon, &p.cli, Some(&helper)))
    });
    #[cfg(not(target_os = "macos"))]
    let found = this_install().map(|(app, daemon, cli)| switch_parts_lines(&app, &daemon, &cli, None));
    Some(match found {
        Ok(lines) => (lines, 0),
        Err(why) => (format!("refused\t{why}"), 1),
    })
}

fn switch_parts_lines(app: &std::path::Path, daemon: &std::path::Path, cli: &std::path::Path, helper: Option<&std::path::Path>) -> String {
    let mut s = format!("app\t{}\ndaemon\t{}\ncli\t{}", app.display(), daemon.display(), cli.display());
    if let Some(h) = helper {
        s.push_str(&format!("\nhelper\t{}", h.display()));
    }
    s
}

#[cfg(target_os = "linux")]
fn start_blocking(password: Option<&[u8]>) -> Result<TakeoverAnswer, String> {
    // An AppImage (its mount `/tmp/.mount_*` goes away with the app) is
    // refused in this_install: K5's daemon unit must name a program that
    // stays.
    let (app, daemon, cli) = this_install().inspect_err(|why| record_failure(Some(SwitchError::before_the_engine(why))))?;
    let ctx = k2_client::takeover::entry::FirstLaunch { this_app: &app, this_daemon: &daemon, this_cli: &cli, version: env!("CARGO_PKG_VERSION") };
    let unit = format!("{}-daemon.service", k2_client::brand::machine::UNIT_PREFIX);
    // The one prompt: the person's login password, before anything changes.
    let report = k2_client::takeover::entry::confirmed(password, &k2_client::k5_bridge::person::check_login_password, || {
        k2_client::takeover::entry::run_on_linux(&ctx, &unit)
    })?;
    record_failure(SwitchError::from_outcome(&report.outcome));
    Ok(answer(&report.outcome))
}

/// A Mac's one prompt was K2's arm (Touch ID or the login password); K5
/// asks nothing more here.
#[cfg(target_os = "macos")]
fn start_blocking(_password: Option<&[u8]>) -> Result<TakeoverAnswer, String> {
    // The bundle, never its program (0.47.2), and the handover helper at
    // the path the takeover derives from it, before anything changes.
    let parts = this_mac_parts()
        .and_then(|p| p.handover_helper().map(|_| p).map_err(|why| parts_missing(&why)))
        .inspect_err(|why| record_failure(Some(SwitchError::before_the_engine(why))))?;
    let ctx = parts.first_launch(env!("CARGO_PKG_VERSION"));
    // PRD 4.3: only once K2 0.46.20 has armed the handover (its socket is
    // there, in the user record's home); else the person finishes it in K2.
    let home = k2_client::k5_bridge::real_home::real_user_home().ok_or("this user has no home in the user record")?;
    if std::fs::symlink_metadata(k2_client::k5_bridge::receive::socket_in(&home)).is_err() {
        return Ok(TakeoverAnswer { outcome: "nothing", detail: "Finish the switch in K2: open K2, then Download K5. It uses this copy.".into() });
    }
    // The receiver's two steps on K5 Handover.app (the receiver lane).
    let report = k2_client::takeover::entry::run_on_mac_with_handover(&ctx);
    record_failure(SwitchError::from_outcome(&report.outcome));
    Ok(answer(&report.outcome))
}

/// A switch that didn't finish: its step and error on stderr and in K5's
/// support folder (`last-switch-error.json`, 0600; 0.47.2), so a K5 opened
/// from Finder, whose stderr goes nowhere, leaves a readable reason. Step
/// names and the engine's error text only.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn record_failure(e: Option<SwitchError>) {
    let Some(e) = e else { return };
    eprintln!("[k5-takeover] the switch didn't finish: {} at {}: {}", e.outcome, e.step.as_deref().unwrap_or("the start"), e.error);
    match k2_client::takeover::switch_error::write(&e, env!("CARGO_PKG_VERSION")) {
        Ok(path) => eprintln!("[k5-takeover] written to {}", path.display()),
        Err(why) => eprintln!("[k5-takeover] the reason couldn't be written: {why}"),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn start_blocking(_password: Option<&[u8]>) -> Result<TakeoverAnswer, String> {
    let _ = this_install;
    Err("the takeover runs on macOS and Linux".to_string())
}

/// The click (Linux AppImage, E2). `password`: Linux's confirm, the
/// person's login password (handed to the system's check once, then
/// wiped); a Mac passes none.
#[tauri::command]
pub async fn k5_takeover_start(password: Option<String>) -> Result<TakeoverAnswer, String> {
    let a = tauri::async_runtime::spawn_blocking(move || {
        let mut password = password.map(String::into_bytes);
        let r = start_blocking(password.as_deref());
        if let Some(p) = password.as_mut() {
            for x in p.iter_mut() {
                // SAFETY: a valid, aligned byte of the vector.
                unsafe { std::ptr::write_volatile(x, 0) };
            }
        }
        r
    })
    .await
    .map_err(|e| e.to_string())??;
    if matches!(a.outcome, "done" | "already") {
        flush_held_after_switch();
    }
    Ok(a)
}

/// The Steward's NIT: what the first screen held in memory (the server
/// list) goes into K5's home once the switch is done, as "Start fresh"
/// writes it; never before (ruling (a)).
fn flush_held_after_switch() {
    let Some(home) = k2_client::paths::home_dir() else { return };
    match k2_client::k5_bridge::home_choice::flush_held_into(&k2_client::k5_bridge::home_choice::home_in(&home)) {
        Ok(names) if !names.is_empty() => eprintln!("[k5-takeover] kept from the first screen: {}", names.join(", ")),
        Ok(_) => {}
        Err(e) => eprintln!("[k5-takeover] what the first screen held couldn't be written: {e}"),
    }
}

/// Every launch of K5's app (the Steward's M2), first thing in `run()`,
/// before anything reads a home or starts the daemon: an earlier takeover
/// that a kill, crash or reboot stopped is finished (K5 committed) or
/// undone (K2 back), with no K2 socket needed. Nothing in progress: nothing
/// happens. The Steward's round-2 fix 2: unless the recovery ended Done or
/// RolledBack with the pending flag down (or there was nothing to recover
/// and no flag), the app holds K5's home for this process: `run()` sees
/// `k5_home_held()` and starts nothing, nothing is written under `~/.k2`,
/// and the window says "Finishing the switch to K5. Open K5 again."
pub fn recover_at_launch() {
    let report = match this_install() {
        Ok((app, daemon, cli)) => {
            let ctx = k2_client::takeover::entry::FirstLaunch { this_app: &app, this_daemon: &daemon, this_cli: &cli, version: env!("CARGO_PKG_VERSION") };
            #[cfg(target_os = "macos")]
            let report = k2_client::takeover::entry::recover_on_mac_at_launch(&ctx);
            #[cfg(target_os = "linux")]
            let report = k2_client::takeover::entry::recover_on_linux_at_launch(&ctx, &format!("{}-daemon.service", k2_client::brand::machine::UNIT_PREFIX));
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let report: Option<k2_client::takeover::entry::Report> = {
                let _ = ctx;
                None
            };
            report
        }
        Err(e) => {
            eprintln!("[boot] the switch to K5's recovery was skipped: {e}");
            None
        }
    };
    if let Some(r) = &report {
        let a = answer(&r.outcome);
        eprintln!("[boot] an interrupted switch to K5 was recovered: {} {}", a.outcome, a.detail);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        record_failure(SwitchError::from_outcome(&r.outcome));
    }
    let flag = match k2_client::k5_bridge::real_home::real_user_home() {
        Some(home) => k2_client::k5_bridge::pending::pending_in(&home),
        None => k2_client::k5_bridge::pending::Pending::No,
    };
    if let Some(why) = k2_client::takeover::entry::hold_after_recovery(k2_client::paths::home_override().is_some(), report.as_ref().map(|r| &r.outcome), &flag) {
        k2_client::k5_bridge::home_choice::hold_unfinished_switch(&why);
    }
}

/// Fix 2's window: the switch didn't finish at this launch; the window
/// shows only "Finishing the switch to K5. Open K5 again."
#[tauri::command]
pub fn k5_switch_unfinished() -> bool {
    k2_client::k5_bridge::home_choice::switch_unfinished()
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

/// The first screen beside an idle K2 home (ruling (a)): whether K5 waits
/// for the person's choice. While it does, the app writes nothing to any
/// home and starts no daemon.
#[tauri::command]
pub fn k5_home_waiting() -> bool {
    // An unfinished switch shows its own state, never the choice.
    crate::k5_home_held() && !k2_client::k5_bridge::home_choice::switch_unfinished()
}

/// The first screen's two buttons, and nothing else.
/// - `"fresh"`: K5 starts on its own `~/.k5` (K2's home stays K2's): the
///   choice is recorded in K5's journal folder, what the first screen held
///   in memory is written into `~/.k5`, and the app starts again (now with
///   its daemon).
/// - `"switch"`: K2's own switch, the signed path: K2 is opened (its "K5 is
///   ready" sheet); K5 writes nothing.
#[tauri::command]
pub fn k5_home_choose(choice: String, app: tauri::AppHandle) -> Result<(), String> {
    let home = k2_client::paths::home_dir().ok_or("no home folder")?;
    match choice.as_str() {
        "fresh" => {
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            k2_client::k5_bridge::home_choice::choose_fresh(&home, uid)?;
            k2_client::k5_bridge::home_choice::flush_held_into(&k2_client::k5_bridge::home_choice::home_in(&home))?;
            app.restart();
        }
        "switch" => {
            #[cfg(target_os = "macos")]
            {
                let st = k2_client::bg_proc::command("/usr/bin/open").args(["-b", "dev.k2.app"]).status().map_err(|e| format!("open K2: {e}"))?;
                if !st.success() {
                    return Err("K2 couldn't be opened".into());
                }
                Ok(())
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err("open K2 and pick Download K5 there".into())
            }
        }
        other => Err(format!("unknown choice {other:?}")),
    }
}

/// The "Finish the switch in K2" wait, polled by the waiting screen every
/// few seconds from `since` (unix seconds, when "Switch from K2" was
/// pressed): `waiting`, `armed` (start the takeover now), `cancelled`
/// (back to the choice), `failed` (6d, with K2's reason), `expired`,
/// `k2-closed`, `timed-out` (back to the choice). Reads K2's home only.
#[tauri::command]
pub fn k5_switch_wait(since: u64) -> Result<serde_json::Value, String> {
    use k2_client::k5_bridge::switch_wait::{facts_in, observe, WaitState};
    let home = k2_client::k5_bridge::real_home::real_user_home().ok_or("this user has no home in the user record")?;
    #[cfg(target_os = "macos")]
    let k2_running = {
        use k2_client::takeover::os::Os;
        !k2_client::takeover::real_os::RealOs::new().app_pids(std::path::Path::new(k2_client::takeover::plan::predecessor::APP_PATH)).is_empty()
    };
    #[cfg(not(target_os = "macos"))]
    let k2_running = true;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let v = match observe(&facts_in(&home, k2_running, now), since) {
        WaitState::Waiting => serde_json::json!({"state": "waiting"}),
        WaitState::Armed => serde_json::json!({"state": "armed"}),
        WaitState::Cancelled { why } => serde_json::json!({"state": "cancelled", "detail": why}),
        WaitState::Failed { reason } => serde_json::json!({"state": "failed", "reason": reason}),
        WaitState::Expired => serde_json::json!({"state": "expired"}),
        WaitState::K2Closed => serde_json::json!({"state": "k2-closed"}),
        WaitState::TimedOut => serde_json::json!({"state": "timed-out"}),
    };
    Ok(v)
}

/// The first screen's watchdog (0.47.3: a finished switch stayed on
/// "Switching from K2…"): whether the takeover's progress record says it
/// finished. The record `Takeover::status()` loads (the plan's `journal`,
/// on a Mac and on Linux `<the journal folder>/takeover-progress.json`),
/// read here without building a plan: Linux's plan runs the switch's
/// preflight, which a read must not depend on. `started`: a record is
/// there. Reads only.
#[tauri::command]
pub fn k5_takeover_status() -> Result<serde_json::Value, String> {
    let home = k2_client::k5_bridge::real_home::real_user_home().ok_or("this user has no home in the user record")?;
    let dir = k2_client::k5_bridge::handoff::journal_dir(&home).ok_or("the switch's journal folder can't be named")?;
    let os = k2_client::takeover::real_os::RealOs::new();
    let j = k2_client::takeover::journal::Journal::load(&os, &dir.join(k2_client::takeover::plan::JOURNAL_FILE))?;
    Ok(serde_json::json!({
        "finished": j.as_ref().is_some_and(|j| j.finished),
        "started": j.is_some(),
    }))
}

/// A later launch on a Mac: K2.app to the Trash once both retire modes ran.
#[tauri::command]
pub fn k5_takeover_trash() -> Result<Option<String>, String> {
    trash_now()
}

/// The after-switch card for the system command links (12-09): the
/// root-owned `/usr/local/bin/k2` (and `k5`/`k2so` where K2 made them)
/// still runs K2.app's CLI. Asked once (`k2_client::takeover::system_cli_link`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLinkOffer {
    /// The links it would repoint.
    pub links: Vec<String>,
    /// What runs them now (K2.app's CLI) and after (this app's).
    pub from: String,
    pub to: String,
    /// The one command a person runs themselves.
    pub manual_command: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLinkAnswer {
    /// `repointed`, `declined` (a no, or the admin prompt cancelled),
    /// `failed`, or `nothing` (no offer now: asked before, or nothing left).
    pub outcome: &'static str,
    /// Shown once after a no or a failure.
    pub manual_command: Option<String>,
    /// Why it failed (for the card and the log).
    pub detail: String,
}

#[cfg(target_os = "macos")]
fn cli_link_offer_now() -> Option<(Vec<k2_client::takeover::system_cli_link::Fix>, PathBuf)> {
    let parts = this_mac_parts().ok()?;
    k2_client::takeover::system_cli_link::offer_on_this_mac(&parts.first_launch(env!("CARGO_PKG_VERSION")))
}

/// Whether to show the card, and what it says. `None`: nothing to ask
/// (not a Mac, not switched, another account uses K2, asked before, or no
/// link left to repoint).
#[tauri::command]
pub fn k5_system_cli_link_offer() -> Option<CliLinkOffer> {
    cli_link_offer_card()
}

#[cfg(target_os = "macos")]
fn cli_link_offer_card() -> Option<CliLinkOffer> {
    use k2_client::takeover::system_cli_link::manual_command;
    let (fixes, _) = cli_link_offer_now()?;
    let first = fixes.first()?;
    Some(CliLinkOffer {
        links: fixes.iter().map(|f| f.link.display().to_string()).collect(),
        from: first.old.display().to_string(),
        to: first.target.display().to_string(),
        manual_command: manual_command(&fixes),
    })
}

/// Linux: `/usr/local/bin` is the packages'; the switch never asks.
#[cfg(not(target_os = "macos"))]
fn cli_link_offer_card() -> Option<CliLinkOffer> {
    None
}

/// The card's answer. `repoint`: macOS's administrator prompt, then the
/// guarded change; otherwise the no. Either way the answer is recorded and
/// the card never comes back.
#[tauri::command]
pub async fn k5_system_cli_link_answer(repoint: bool) -> Result<CliLinkAnswer, String> {
    tauri::async_runtime::spawn_blocking(move || cli_link_answer_blocking(repoint)).await.map_err(|e| e.to_string())?
}

#[cfg(not(target_os = "macos"))]
fn cli_link_answer_blocking(_repoint: bool) -> Result<CliLinkAnswer, String> {
    Ok(CliLinkAnswer { outcome: "nothing", manual_command: None, detail: String::new() })
}

#[cfg(target_os = "macos")]
fn cli_link_answer_blocking(repoint: bool) -> Result<CliLinkAnswer, String> {
    use k2_client::takeover::system_cli_link::{manual_command, record_in, repoint_with_admin_prompt, Answer};
    let Some((fixes, dir)) = cli_link_offer_now() else {
        return Ok(CliLinkAnswer { outcome: "nothing", manual_command: None, detail: String::new() });
    };
    let manual = manual_command(&fixes);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (answer, detail) = if !repoint {
        (Answer::Declined, String::new())
    } else {
        let names: Vec<String> = fixes.iter().filter_map(|f| f.link.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        let product = k2_client::brand::PRODUCT_NAME;
        let prompt = format!("{product} wants to point the {} command in /usr/local/bin at {product}.", names.join(" and "));
        match repoint_with_admin_prompt(&fixes, &prompt) {
            Ok(true) => (Answer::Repointed, String::new()),
            Ok(false) => (Answer::Declined, String::new()),
            Err(why) => {
                eprintln!("[k5-cli-link] {why}");
                (Answer::Failed, why)
            }
        }
    };
    record_in(&dir, answer, now)?;
    Ok(match answer {
        Answer::Repointed => CliLinkAnswer { outcome: "repointed", manual_command: None, detail },
        Answer::Declined => CliLinkAnswer { outcome: "declined", manual_command: Some(manual), detail },
        Answer::Failed => CliLinkAnswer { outcome: "failed", manual_command: Some(manual), detail },
    })
}
