//! The calls K5's app makes: run the takeover (macOS: from the handover's
//! flow, with the receiver's hooks; a Linux AppImage: from the click in
//! K5 after the download, runbook 4.3 / E2), and later, the Trash.
//!
//! Dark: unless this build is the k5 brand AND its brand file allows a
//! takeover (`[install] takeover`), every call returns at once and touches
//! nothing. With the home override set (tests) it does nothing either.
//!
//! **The homes and folders are found exactly as K2 finds them** (PRD
//! 12.3.7 MUST 4): the user home from the user record
//! (`k5_bridge::real_home`), never `HOME` or `XDG_STATE_HOME`.

use std::path::{Path, PathBuf};

use super::hooks::HandStep;
use super::plan::OwnIds;
use super::Outcome;

/// The brand that takes over a K2 install.
pub const TAKEOVER_BRAND: &str = "k5";

/// The hooks a Mac takeover can't go without (PRD 6.9 steps 2 and 6): on
/// a Mac the vault key comes over only through the receiver, so a build
/// without it refuses rather than move a home whose vault K5 can't open.
/// `app-reads-handover`: the helper checks only access lists, so K5's app
/// reads its items itself before K5's daemon starts (receiver round 2).
pub const MAC_REQUIRED_HOOKS: [&str; 3] = ["receive-handover", "write-vault-key", "app-reads-handover"];

/// What this app is, from the caller (the app knows its own bundle).
pub struct FirstLaunch<'a> {
    /// This app's bundle (`/Applications/K5.app`), or the AppImage.
    pub this_app: &'a Path,
    /// The daemon inside it, links resolved (the marker's owner.binary).
    pub this_daemon: &'a Path,
    /// The CLI inside it that the `k2`/`k5` links should run.
    pub this_cli: &'a Path,
    /// This app's version (`0.47.0`).
    pub version: &'a str,
}

/// The handover helper's program file (`scripts/macos-handover-helper-app.sh`).
pub const HANDOVER_EXE: &str = "k5-handover";

/// The handover helper's program inside the Mac app bundle `app`:
/// `<app>/Contents/Helpers/K5 Handover.app/Contents/MacOS/k5-handover`.
pub fn handover_helper_in(app: &Path) -> PathBuf {
    app.join("Contents").join("Helpers").join(crate::k5_bridge::peer::RECEIVER_BUNDLE).join("Contents").join("MacOS").join(HANDOVER_EXE)
}

/// A Mac app's bundle from its own program (0.47.2): `<X>.app` for
/// `<X>.app/Contents/MacOS/<program>`, what [`FirstLaunch::this_app`] must
/// be on a Mac. 0.47.1 passed the program itself, so the helper's path
/// ([`handover_helper_in`]) never existed and every switch rolled back.
/// Any other shape is refused: a guess would name the wrong bundle.
pub fn mac_app_bundle(exe: &Path) -> Result<PathBuf, String> {
    crate::daemon_lifecycle::app_contents_of_bundle_exe(exe)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} isn't an app's program (<name>.app/Contents/MacOS/<program>)", exe.display()))
}

impl FirstLaunch<'_> {
    /// The handover helper the Mac takeover starts, inside [`Self::this_app`].
    pub fn handover_helper(&self) -> PathBuf {
        handover_helper_in(self.this_app)
    }
}

/// A Mac app's own parts, found from its program as the switch uses them
/// (0.47.2): the bundle (never the program), the daemon nested in it and
/// the shell CLI (`k2_client::bundled_script`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacParts {
    /// `<X>.app` ([`mac_app_bundle`]).
    pub app: PathBuf,
    /// `<X>.app/Contents/Helpers/<daemon app>/Contents/MacOS/k2-daemon`.
    pub daemon: PathBuf,
    /// `<X>.app/Contents/Resources/_up_/cli/k2`.
    pub cli: PathBuf,
}

impl MacParts {
    /// The takeover's view of this app.
    pub fn first_launch<'a>(&'a self, version: &'a str) -> FirstLaunch<'a> {
        FirstLaunch { this_app: &self.app, this_daemon: &self.daemon, this_cli: &self.cli, version }
    }

    /// The handover helper's program at the path the takeover derives
    /// ([`FirstLaunch::handover_helper`]), or why it isn't there.
    pub fn handover_helper(&self) -> Result<PathBuf, String> {
        let helper = self.first_launch("").handover_helper();
        if helper.is_file() {
            Ok(helper)
        } else {
            Err(format!("this app's handover helper isn't in it ({})", helper.display()))
        }
    }
}

/// [`MacParts`] for the app whose program is `exe`; a part that isn't
/// there is refused with which one.
pub fn mac_parts_for_exe(exe: &Path) -> Result<MacParts, String> {
    let app = mac_app_bundle(exe)?;
    let daemon = crate::daemon_lifecycle::nested_daemon_path(&app.join("Contents"));
    if !daemon.is_file() {
        return Err("this app's daemon isn't beside it".into());
    }
    let cli = crate::bundled_script::bundled_script_for_exe(exe).ok_or("this app's command isn't beside it")?;
    Ok(MacParts { app, daemon, cli })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub outcome: Outcome,
    /// Set when the takeover finished: K2.app to the Trash, or why not.
    pub trash: Option<Result<String, String>>,
}

/// Is the takeover on in this build?
pub fn enabled_for(brand_id: &str, brand_allows: bool, home_override: bool) -> bool {
    brand_id == TAKEOVER_BRAND && brand_allows && !home_override
}

fn enabled() -> bool {
    enabled_for(crate::brand::BRAND_ID, crate::brand::install::TAKEOVER, crate::paths::home_override().is_some())
}

/// [`enabled_for`] for this build (the after-switch offers ask it too).
pub fn takeover_enabled() -> bool {
    enabled()
}

/// The command names this build links: its own, then its aliases.
pub fn own_cli_names() -> Vec<&'static str> {
    let mut v = vec![crate::brand::CLI_NAME];
    v.extend(crate::brand::CLI_ALIASES.iter().copied());
    v
}

/// This build's ids, from the brand (L1).
pub fn own_ids<'a>(cli_names: &'a [&'static str], version: &'a str) -> OwnIds<'a> {
    OwnIds { bundle_id: crate::brand::ids::APP, launch_agents: crate::brand::ids::LAUNCHD_LABELS, cli_names, version }
}

/// Whether `hooks` carry what a Mac takeover needs.
pub fn mac_hooks_complete(hooks: &[&dyn HandStep]) -> Result<(), String> {
    for id in MAC_REQUIRED_HOOKS {
        if !hooks.iter().any(|h| h.id() == id) {
            return Err(format!("this build has no {id} step (the handover helper); nothing was changed"));
        }
    }
    Ok(())
}

fn off() -> Report {
    Report { outcome: Outcome::NothingToTakeOver("the takeover is off in this build".into()), trash: None }
}

/// Run the takeover on a Mac with the handover's hooks (the receiver's
/// `receive-handover` and `write-vault-key`, C6), then try the Trash.
#[cfg(target_os = "macos")]
pub fn run_on_mac(ctx: &FirstLaunch<'_>, hooks: Vec<&dyn HandStep>) -> Report {
    if !enabled() {
        return off();
    }
    if let Err(e) = mac_hooks_complete(&hooks) {
        return Report { outcome: Outcome::Refused(e), trash: None };
    }
    let Some(user_home) = crate::k5_bridge::real_home::real_user_home() else {
        return Report { outcome: Outcome::Refused("no user record for this account".into()), trash: None };
    };
    let names = own_cli_names();
    let own = own_ids(&names, ctx.version);
    let Some(plan) = super::plan::Plan::for_this_mac(&user_home, ctx.this_app, ctx.this_daemon, ctx.this_cli, &own) else {
        return Report { outcome: Outcome::Refused("K5's journal folder can't be named".into()), trash: None };
    };
    let os = super::real_os::RealOs::new();
    let t = super::Takeover::new(plan, &os, hooks);
    let outcome = t.run();
    let trash = matches!(outcome, Outcome::Done(_)).then(|| t.trash_old());
    crate::log_debug!("[takeover] {outcome:?}; trash: {trash:?}");
    Report { outcome, trash }
}

/// After the launch's recovery (the Steward's round-2 fix 2): why K5's app
/// must hold its home (write nothing under `~/.k2`, start no daemon, show
/// "Finishing the switch to K5. Open K5 again."), or `None` to go on.
/// Only a recovery that ended `Done` or `RolledBack` with the pending flag
/// down goes on; with nothing to recover (or the recovery skipped: no
/// install, no plan), the flag alone decides. `home_override`: a dev run
/// on another home, which writes nowhere near `~/.k2`.
pub fn hold_after_recovery(home_override: bool, outcome: Option<&super::Outcome>, flag: &crate::k5_bridge::pending::Pending) -> Option<String> {
    use super::Outcome;
    if home_override {
        return None;
    }
    match outcome {
        None | Some(Outcome::Done(_)) | Some(Outcome::RolledBack { .. }) => {}
        Some(other) => return Some(format!("the recovery didn't finish: {other:?}")),
    }
    match flag {
        crate::k5_bridge::pending::Pending::No => None,
        crate::k5_bridge::pending::Pending::Yes { path, why, .. } => Some(format!(
            "a switch is still pending ({}{})",
            path.display(),
            why.as_deref().map(|w| format!(": {w}")).unwrap_or_default()
        )),
    }
}

/// The recovery at every launch (the Steward's M2), on any engine: an
/// earlier run a kill, crash or reboot stopped is finished (committed) or
/// undone (K2 back), with no K2 socket needed. `None`: no takeover is in
/// progress. The app calls it before anything reads a home or starts a
/// daemon, so K5's daemon never boots on K2's home with a switch half done.
pub fn recover_with(t: &super::Takeover<'_>) -> Option<Report> {
    let outcome = t.recover()?;
    crate::log_debug!("[takeover] recovery at launch: {outcome:?}");
    Some(Report { outcome, trash: None })
}

/// [`recover_with`] on a Mac, with the receiver's hooks (the undo sweeps
/// what the handover wrote under K5's names, 12.2).
#[cfg(target_os = "macos")]
pub fn recover_on_mac_at_launch(ctx: &FirstLaunch<'_>) -> Option<Report> {
    if !enabled() {
        return None;
    }
    let user_home = crate::k5_bridge::real_home::real_user_home()?;
    let names = own_cli_names();
    let own = own_ids(&names, ctx.version);
    let plan = super::plan::Plan::for_this_mac(&user_home, ctx.this_app, ctx.this_daemon, ctx.this_cli, &own)?;
    let os = super::real_os::RealOs::new();
    with_mac_handover(ctx, |hooks| recover_with(&super::Takeover::new(plan, &os, hooks)))
}

/// The Mac takeover with the receiver's two steps on the real helper
/// (`K5.app/Contents/Helpers/K5 Handover.app`, the receiver lane's
/// `HelperClient`) and K5's vault items deleted after any undo (12.2).
#[cfg(target_os = "macos")]
pub fn run_on_mac_with_handover(ctx: &FirstLaunch<'_>) -> Report {
    with_mac_handover(ctx, |hooks| run_on_mac(ctx, hooks))
}

/// The receiver's three steps on the real helper, for `f`.
#[cfg(target_os = "macos")]
fn with_mac_handover<R>(ctx: &FirstLaunch<'_>, f: impl FnOnce(Vec<&dyn HandStep>) -> R) -> R {
    use super::handover_hooks::{Handover, HelperPipe, K2Wait};
    let exe = ctx.handover_helper();
    let spawn = move || -> Result<Box<dyn HelperPipe>, String> {
        crate::k5_bridge::receive::control::HelperClient::spawn(&exe)
            .map(|c| Box::new(c) as Box<dyn HelperPipe>)
            .map_err(|e| format!("start {}: {e}", exe.display()))
    };
    let names = crate::k5_bridge::receive::K5Names::this_build();
    let kc = crate::k5_bridge::mac::keychain::MacKeychain;
    // The undo's sweep reads committed_in(<user home>) at the delete (the
    // Steward): the user record's home, as the receiver's own check reads it.
    let real_home = crate::k5_bridge::real_home::real_user_home();
    // K5's vault items trust K5's daemon only (the helper writes them so):
    // only that program may delete them (0.47.3).
    let daemon = ctx.this_daemon.to_path_buf();
    let daemon_sweep = move || run_vault_sweep(&daemon);
    let delete = || match &real_home {
        Some(h) => super::handover_hooks::sweep_after_undo(&kc, &names, h, &daemon_sweep),
        None => Err("no home for this user: the handover's items are kept".to_string()),
    };
    let app_reads = || super::reads::read_all(&kc, &super::reads::app_services(&names));
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Whether K2's app, which hands its items to its daemon, still runs.
    let k2_app_runs = || {
        use super::os::Os;
        !super::real_os::RealOs::new().app_pids(Path::new(super::plan::predecessor::APP_PATH)).is_empty()
    };
    let handover = Handover::new(&spawn, &delete, &app_reads, &now, K2Wait::real(&k2_app_runs));
    let (receive, write_vault, app_reads) = handover.steps();
    f(vec![&receive as &dyn HandStep, &write_vault, &app_reads])
}

/// `<daemon> --k5-vault-sweep` (`super::VAULT_SWEEP_ARG`): K5's daemon
/// deletes every K5 vault item; exit 0 means none is left.
#[cfg(target_os = "macos")]
pub fn run_vault_sweep(daemon: &Path) -> Result<(), String> {
    let out = crate::bg_proc::command(daemon).arg(super::VAULT_SWEEP_ARG).output().map_err(|e| format!("run {}: {e}", daemon.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(format!("{} {} (exit {}): {}", daemon.display(), super::VAULT_SWEEP_ARG, out.status.code().unwrap_or(-1), err.trim()))
}

/// A later launch on a Mac: move K2.app to the Trash once K5's daemon has
/// recorded both retire modes (PRD 6.9 step 15). Nothing before.
#[cfg(target_os = "macos")]
pub fn trash_when_retired(ctx: &FirstLaunch<'_>) -> Option<Result<String, String>> {
    if !enabled() {
        return None;
    }
    let user_home = crate::k5_bridge::real_home::real_user_home()?;
    let names = own_cli_names();
    let own = own_ids(&names, ctx.version);
    let plan = super::plan::Plan::for_this_mac(&user_home, ctx.this_app, ctx.this_daemon, ctx.this_cli, &own)?;
    let os = super::real_os::RealOs::new();
    let t = super::Takeover::new(plan, &os, Vec::new());
    match t.status() {
        Ok(Some(j)) if j.finished && !j.trashed => Some(t.trash_old()),
        _ => None,
    }
}

/// The Linux AppImage's takeover, started by the person's click in K5
/// after the download (runbook 4.3, E2). K2's daemon is the
/// `k2-daemon.service` user unit; K5's is `unit` (written by the plan).
/// What the screen says when the switch wasn't confirmed.
pub const NOT_CONFIRMED: &str = "Not confirmed, so nothing was changed.";
/// What the screen says when the Linux confirm has no password yet.
pub const ASK_LOGIN_PASSWORD: &str = "Confirm the switch with your login password.";

/// "Confirm the switch" is the one prompt in a normal
/// switch. On a Linux desktop K5 takes over from its own app (K2 has no
/// arm there), so K5 asks it: the person's login password, checked once by
/// `check` (the system's `unix_chkpwd`, `k5_bridge::person`) before `run`
/// changes anything. No password, or a wrong one: `run` never starts.
/// Never the vault password.
pub fn confirmed<R>(password: Option<&[u8]>, check: &dyn Fn(&[u8]) -> Result<(), String>, run: impl FnOnce() -> R) -> Result<R, String> {
    let password = password.filter(|p| !p.is_empty()).ok_or(ASK_LOGIN_PASSWORD)?;
    check(password).map_err(|_| NOT_CONFIRMED.to_string())?;
    Ok(run())
}

/// The Linux switch's checks before anything changes (the Kessel Steward,
/// 0.47.3), in order:
///
/// 1. No system unit named `unit` under `root` (`/` for real;
///    [`super::plan::system_unit_named`]): K5 writes its own user unit of
///    that name and never two units for one daemon
///    ([`super::plan::system_unit_refusal`]: what was found, where, and how
///    it goes away).
/// 2. `daemon` (the unit's `ExecStart`) and `cli` (what the command's links
///    run), found beside the app, resolved to their real paths (links
///    followed), each pass `trust` ([`crate::bundled_script::require_root_owned`]
///    for real): files only root can change.
///
/// `Ok((daemon, cli))` are the RESOLVED paths, and the only ones the plan
/// may write (the unit's `ExecStart`, the `~/.local/bin` links): a link in
/// a folder the person can write would pass the check today and could be
/// pointed elsewhere tomorrow; the file it resolved to can't be. `Err` is
/// the refusal the screen shows; nothing has been written.
pub fn linux_preflight(root: &Path, unit: &str, daemon: &Path, cli: &Path, trust: &dyn Fn(&Path) -> Result<(), String>) -> Result<(PathBuf, PathBuf), String> {
    let product = crate::brand::PRODUCT_NAME;
    if let Some(found) = super::plan::system_unit_named(root, unit) {
        return Err(super::plan::system_unit_refusal(product, unit, &found));
    }
    let resolve = |what: &str, path: &Path| -> Result<PathBuf, String> {
        let real = std::fs::canonicalize(path).map_err(|e| crate::bundled_script::not_root_owned_refusal(product, what, path, &format!("it can't be resolved: {e}")))?;
        trust(&real).map_err(|why| crate::bundled_script::not_root_owned_refusal(product, what, &real, &why))?;
        Ok(real)
    };
    Ok((resolve("daemon", daemon)?, resolve("command", cli)?))
}

/// The Linux switch's plan for the person whose home is `user_home`, after
/// [`linux_preflight`] passed on `root` with `trust`: K5's user unit runs
/// the RESOLVED daemon and the command's links point at the RESOLVED
/// command. The engine ([`run_on_linux`]) and the launch's recovery
/// ([`recover_on_linux_at_launch`]) both build it here.
pub fn linux_plan(user_home: &Path, ctx: &FirstLaunch<'_>, unit: &str, root: &Path, trust: &dyn Fn(&Path) -> Result<(), String>) -> Result<super::plan::Plan, String> {
    let (daemon, cli) = linux_preflight(root, unit, ctx.this_daemon, ctx.this_cli, trust)?;
    let names = own_cli_names();
    let own = own_ids(&names, ctx.version);
    let body = super::plan::linux_unit(&format!("{} daemon", crate::brand::PRODUCT_NAME), &daemon);
    super::plan::Plan::for_this_linux(user_home, ctx.this_app, &daemon, &cli, unit, body.into_bytes(), &own).ok_or_else(|| "K5's journal folder can't be named".to_string())
}

/// Whether the launch's recovery has anything to finish or undo under
/// `user_home`: a journal there that isn't finished and lists a step (what
/// `Takeover::recover` acts on). A journal that can't be read counts as
/// work (the recovery then refuses, as it does). Only then does the
/// recovery run [`linux_preflight`]: a refusal with nothing to recover
/// would hold K5's home at every launch.
pub fn linux_recovery_pending(user_home: &Path, os: &dyn super::os::Os) -> bool {
    let Some(dir) = crate::k5_bridge::handoff::journal_dir(user_home) else {
        return false;
    };
    match super::journal::Journal::load(os, &dir.join(super::plan::JOURNAL_FILE)) {
        Ok(None) => false,
        Ok(Some(j)) => !j.finished && !j.entries.is_empty(),
        Err(_) => true,
    }
}

/// No serve: on Linux the vault key moves with the home (PRD 15.1). The
/// caller confirmed the switch first ([`confirmed`]).
#[cfg(target_os = "linux")]
pub fn run_on_linux(ctx: &FirstLaunch<'_>, unit: &str) -> Report {
    if !enabled() {
        return off();
    }
    let Some(user_home) = crate::k5_bridge::real_home::real_user_home() else {
        return Report { outcome: Outcome::Refused("no user record for this account".into()), trash: None };
    };
    let plan = match linux_plan(&user_home, ctx, unit, Path::new("/"), &crate::bundled_script::require_root_owned) {
        Ok(p) => p,
        Err(why) => return Report { outcome: Outcome::Refused(why), trash: None },
    };
    let os = super::real_os::RealOs::new();
    let t = super::Takeover::new(plan, &os, Vec::new());
    let outcome = t.run();
    crate::log_debug!("[takeover] {outcome:?}");
    Report { outcome, trash: None }
}

/// [`recover_with`] on a Linux desktop (M2). With an unfinished run to
/// recover ([`linux_recovery_pending`]) the plan passes the same preflight
/// as the run ([`linux_plan`]); refused, the recovery writes nothing and
/// answers the refusal (the app holds K5's home and says why).
#[cfg(target_os = "linux")]
pub fn recover_on_linux_at_launch(ctx: &FirstLaunch<'_>, unit: &str) -> Option<Report> {
    if !enabled() {
        return None;
    }
    let user_home = crate::k5_bridge::real_home::real_user_home()?;
    let os = super::real_os::RealOs::new();
    if !linux_recovery_pending(&user_home, &os) {
        return None;
    }
    let plan = match linux_plan(&user_home, ctx, unit, Path::new("/"), &crate::bundled_script::require_root_owned) {
        Ok(p) => p,
        Err(why) => {
            crate::log_debug!("[takeover] recovery at launch refused: {why}");
            return Some(Report { outcome: Outcome::Refused(why), trash: None });
        }
    };
    recover_with(&super::Takeover::new(plan, &os, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Linux: the switch is confirmed with the login
    /// password, checked exactly once; with none or a wrong one, nothing
    /// runs.
    #[test]
    fn the_linux_switch_is_confirmed_once_with_the_login_password() {
        use std::cell::Cell;
        let (checks, runs) = (Cell::new(0u32), Cell::new(0u32));
        let check = |p: &[u8]| {
            checks.set(checks.get() + 1);
            if p == b"right horse" {
                Ok(())
            } else {
                Err("no".to_string())
            }
        };
        let run = || runs.set(runs.get() + 1);
        assert_eq!(confirmed(None, &check, run), Err(ASK_LOGIN_PASSWORD.to_string()));
        assert_eq!(confirmed(Some(b""), &check, run), Err(ASK_LOGIN_PASSWORD.to_string()));
        assert_eq!((checks.get(), runs.get()), (0, 0), "no password: nothing asked, nothing run");
        assert_eq!(confirmed(Some(b"wrong horse"), &check, run), Err(NOT_CONFIRMED.to_string()));
        assert_eq!((checks.get(), runs.get()), (1, 0), "a wrong password: nothing run");
        assert_eq!(confirmed(Some(b"right horse"), &check, run), Ok(()));
        assert_eq!((checks.get(), runs.get()), (2, 1), "one check, then the switch");
    }

    /// The app's Linux start goes through the confirm with the system's
    /// password check before the engine; the Mac start has no prompt of
    /// its own (its one prompt is K2's arm).
    #[test]
    fn the_apps_linux_start_confirms_before_the_engine() {
        let app = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
        let linux = &app[app.find("#[cfg(target_os = \"linux\")]\nfn start_blocking(").expect("the Linux start")..];
        let linux = &linux[..linux.find("\n}\n").expect("its end")];
        let confirm = linux.find("takeover::entry::confirmed(").expect("the confirm");
        assert!(linux.contains("person::check_login_password"));
        assert!(confirm < linux.find("run_on_linux(").expect("the engine"));
        let mac = &app[app.find("#[cfg(target_os = \"macos\")]\nfn start_blocking(").expect("the Mac start")..];
        let mac = &mac[..mac.find("\n}\n").expect("its end")];
        for ask in ["confirmed(", "local_auth", "person::", "check_login_password"] {
            assert!(!mac.contains(ask), "the Mac start asks ({ask})");
        }
    }

    fn temp_root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k5-preflight-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    /// A stand-in install under `r`: the daemon and the command as files.
    fn installed(r: &Path) -> (PathBuf, PathBuf) {
        let daemon = r.join("usr/bin/k2-daemon");
        let cli = r.join("usr/lib/K5/_up_/cli/k2");
        for p in [&daemon, &cli] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        (daemon, cli)
    }

    /// The Steward's name clash (0.47.3): a system unit of K5's unit's name
    /// in any of systemd's system folders (present, masked, unreadable)
    /// refuses the switch before anything else is looked at, saying what
    /// was found and where; the same name as a user unit doesn't.
    #[test]
    fn a_system_unit_of_the_same_name_refuses_the_linux_switch() {
        use std::cell::Cell;
        let unit = "k2-daemon.service";
        let trusted = Cell::new(0u32);
        let trust = |_: &Path| -> Result<(), String> {
            trusted.set(trusted.get() + 1);
            Ok(())
        };
        let r = temp_root("none");
        let (daemon, cli) = installed(&r);
        std::fs::create_dir_all(r.join("usr/lib/systemd/user")).unwrap();
        std::fs::write(r.join("usr/lib/systemd/user").join(unit), b"[Unit]\n").unwrap();
        assert_eq!(super::super::plan::system_unit_named(&r, unit), None, "a user unit is not a system unit");
        assert_eq!(linux_preflight(&r, unit, &daemon, &cli, &trust), Ok((daemon.clone(), cli.clone())));
        assert_eq!(trusted.get(), 2, "the daemon and the command are both checked");
        std::fs::remove_dir_all(&r).unwrap();

        let product = crate::brand::PRODUCT_NAME;
        for dir in super::super::plan::SYSTEM_UNIT_DIRS {
            for kind in ["present", "masked", "unreadable"] {
                let r = temp_root("clash");
                let (daemon, cli) = installed(&r);
                let found = r.join(dir).join(unit);
                std::fs::create_dir_all(found.parent().unwrap()).unwrap();
                match kind {
                    "present" => std::fs::write(&found, b"[Service]\nExecStart=/usr/local/bin/k2-daemon\n").unwrap(),
                    "masked" => std::os::unix::fs::symlink("/dev/null", &found).unwrap(),
                    _ => std::os::unix::fs::symlink(r.join("gone"), &found).unwrap(),
                }
                trusted.set(0);
                let e = linux_preflight(&r, unit, &daemon, &cli, &trust).unwrap_err();
                let seen = super::super::plan::system_unit_named(&r, unit).expect("found");
                assert_eq!(e, super::super::plan::system_unit_refusal(product, unit, &seen), "{dir} {kind}");
                assert!(e.contains(&found.display().to_string()) && e.contains("one daemon per name"), "{e}");
                assert!(!e.contains("runs its daemon"), "{e}");
                match kind {
                    "present" => assert!(e.starts_with("a system service k2-daemon.service is installed at ") && e.contains("A server moves to"), "{e}"),
                    "masked" => assert!(e.starts_with("a masked system service k2-daemon.service is at ") && !e.contains("installed") && !e.contains("A server moves to"), "{e}"),
                    _ => assert!(e.contains("can't be read") && e.contains("may be installed there") && !e.contains("A server moves to"), "{e}"),
                }
                if dir.starts_with("usr/lib/") || dir.starts_with("lib/") {
                    assert!(e.contains("remove the package that owns it") && !e.contains("sudo rm"), "{dir} {kind}: {e}");
                }
                assert_eq!(trusted.get(), 0, "{dir} {kind}: refused before anything else");
                std::fs::remove_dir_all(&r).unwrap();
            }
        }
    }

    /// The Steward's exe-relative trust (0.47.3): a daemon or a command
    /// that fails the trust check refuses the switch, naming which and why.
    #[test]
    fn an_untrusted_daemon_or_command_refuses_the_linux_switch() {
        let r = temp_root("trust");
        let (daemon, cli) = installed(&r);
        let unit = "k2-daemon.service";
        let untrusted = |bad: PathBuf| move |p: &Path| if p == bad { Err(format!("{} is owned by uid 1000, not root", p.display())) } else { Ok(()) };
        let e = linux_preflight(&r, unit, &daemon, &cli, &untrusted(daemon.clone())).unwrap_err();
        assert_eq!(e, crate::bundled_script::not_root_owned_refusal(crate::brand::PRODUCT_NAME, "daemon", &daemon, &format!("{} is owned by uid 1000, not root", daemon.display())));
        let e = linux_preflight(&r, unit, &daemon, &cli, &untrusted(cli.clone())).unwrap_err();
        assert!(e.contains(&format!("its command at {}", cli.display())), "{e}");
        let e = linux_preflight(&r, unit, &r.join("usr/bin/missing"), &cli, &|_| Ok(())).unwrap_err();
        assert!(e.contains("its daemon at") && e.contains("it can't be resolved"), "{e}");
        std::fs::remove_dir_all(&r).unwrap();
    }

    /// The Steward (0.47.3): the unit's ExecStart and the command's links
    /// name the RESOLVED files, never the links that were found. A link in
    /// a folder the person can write passes today and could be pointed
    /// elsewhere tomorrow; the plan never names it.
    #[test]
    fn the_plan_writes_the_resolved_daemon_and_command_never_a_link() {
        let r = temp_root("canonical");
        let (real_daemon, real_cli) = installed(&r);
        let writable = r.join("home/p/apps");
        std::fs::create_dir_all(&writable).unwrap();
        let link_daemon = writable.join("k2-daemon");
        let link_cli = writable.join("k2");
        std::os::unix::fs::symlink(&real_daemon, &link_daemon).unwrap();
        std::os::unix::fs::symlink(&real_cli, &link_cli).unwrap();
        // Trust only what is under usr/ (the stand-in for root's folders).
        let usr = r.join("usr");
        let checked = std::cell::RefCell::new(Vec::new());
        let trust = |p: &Path| -> Result<(), String> {
            checked.borrow_mut().push(p.to_path_buf());
            if p.starts_with(&usr) {
                Ok(())
            } else {
                Err(format!("{} is not root's", p.display()))
            }
        };
        let unit = "k2-daemon.service";
        let (d, c) = linux_preflight(&r, unit, &link_daemon, &link_cli, &trust).expect("the links resolve into root's folders");
        assert_eq!((d, c), (real_daemon.clone(), real_cli.clone()));
        assert_eq!(*checked.borrow(), vec![real_daemon.clone(), real_cli.clone()], "the resolved files are what is checked");

        let home = r.join("home/p");
        let app = r.join("usr/bin/k5-app");
        std::fs::write(&app, b"x").unwrap();
        let ctx = FirstLaunch { this_app: &app, this_daemon: &link_daemon, this_cli: &link_cli, version: "0.47.3" };
        let plan = linux_plan(&home, &ctx, unit, &r, &trust).expect("plan");
        assert_eq!(plan.owner_binary, real_daemon);
        let body = String::from_utf8(plan.new_daemon_file.clone().expect("the unit")).unwrap();
        assert!(body.contains(&format!("ExecStart=\"{}\"", real_daemon.display())), "{body}");
        assert!(!body.contains(&writable.display().to_string()), "the unit never names the link: {body}");
        assert!(!plan.cli_links.is_empty());
        for l in &plan.cli_links {
            assert_eq!(l.target, real_cli, "{l:?}");
        }
        // A link that resolves outside root's folders is refused, naming
        // the file it resolved to.
        let elsewhere = r.join("home/p/evil-daemon");
        std::fs::write(&elsewhere, b"x").unwrap();
        std::fs::remove_file(&link_daemon).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &link_daemon).unwrap();
        let e = linux_plan(&home, &ctx, unit, &r, &trust).unwrap_err();
        assert!(e.contains(&format!("its daemon at {}", elsewhere.display())) && e.contains("is not root's"), "{e}");
        std::fs::remove_dir_all(&r).unwrap();
    }

    /// The launch's recovery runs the preflight only with an unfinished run
    /// to recover: no journal, a finished one or one with no step is
    /// nothing; one that lists a step, or can't be read, is work.
    #[test]
    fn the_recovery_preflights_only_an_unfinished_run() {
        use super::super::journal::{Entry, Journal, State};
        let home = temp_root("recovery");
        let os = super::super::real_os::RealOs::new();
        assert!(!linux_recovery_pending(&home, &os), "no journal");
        let path = crate::k5_bridge::handoff::journal_dir(&home).unwrap().join(super::super::plan::JOURNAL_FILE);
        let mut j = Journal::new(1);
        j.save(&os, &path).unwrap();
        assert!(!linux_recovery_pending(&home, &os), "no step");
        j.entries.push(Entry { step: "pending-flag".into(), state: State::Done, at: 1, detail: String::new(), data: serde_json::Value::Null });
        j.save(&os, &path).unwrap();
        assert!(linux_recovery_pending(&home, &os), "a step to undo");
        j.finished = true;
        j.save(&os, &path).unwrap();
        assert!(!linux_recovery_pending(&home, &os), "finished");
        std::fs::write(&path, b"not json").unwrap();
        assert!(linux_recovery_pending(&home, &os), "unreadable counts as work");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// The app's Linux engine and the launch's recovery build the plan
    /// through the preflight on `/` with the real root-owned check; the
    /// recovery only with an unfinished run.
    #[test]
    fn the_linux_engine_and_recovery_plan_through_the_preflight() {
        let src = include_str!("entry.rs");
        let body = |name: &str| {
            let f = &src[src.find(name).unwrap_or_else(|| panic!("{name}"))..];
            f[..f.find("\n}\n").expect("its end")].to_string()
        };
        let want = "linux_plan(&user_home, ctx, unit, Path::new(\"/\"), &crate::bundled_script::require_root_owned)";
        let run = body("pub fn run_on_linux(");
        assert!(run.contains(want) && !run.contains("Plan::for_this_linux("), "{run}");
        let rec = body("pub fn recover_on_linux_at_launch(");
        let pending = rec.find("linux_recovery_pending(&user_home, &os)").expect("the pending check");
        assert!(pending < rec.find(want).expect("the preflight") && !rec.contains("Plan::for_this_linux("), "{rec}");
        let plan = body("pub fn linux_plan(");
        assert!(plan.find("linux_preflight(").expect("preflight") < plan.find("Plan::for_this_linux(").expect("plan"));
        assert!(plan.contains("linux_unit(") && plan.contains("&daemon") && plan.contains("&cli"), "{plan}");
    }

    #[test]
    fn only_a_k5_build_that_allows_it_with_the_real_home_takes_over() {
        assert!(enabled_for("k5", true, false));
        assert!(!enabled_for("k2", true, false), "the default brand never takes over");
        assert!(!enabled_for("xy", true, false));
        assert!(!enabled_for("k5-preview", false, false), "the preview brand turns it off");
        assert!(!enabled_for("k5", false, false), "a k5 brand file with takeover = false");
        assert!(!enabled_for("k5", true, true), "the home override (tests) never does");
    }

    /// The default brand's build answers "off" before anything else.
    #[test]
    fn the_default_brand_build_is_off() {
        if crate::brand::BRAND_ID == "k2" {
            assert!(!enabled());
        }
    }

    /// The ids come from the brand: the daemon's label first (the engine
    /// starts that one) and the command's own name.
    #[test]
    fn this_builds_ids_are_the_brands() {
        let names = own_cli_names();
        let own = own_ids(&names, "0.47.0");
        assert_eq!(own.bundle_id, crate::brand::ids::APP);
        assert_eq!(own.launch_agents[0], crate::brand::ids::LAUNCHD_DAEMON);
        assert_eq!(own.cli_names[0], crate::brand::CLI_NAME);
    }

    struct Named(&'static str);
    impl HandStep for Named {
        fn id(&self) -> &'static str {
            self.0
        }
        fn place(&self) -> super::super::hooks::Place {
            super::super::hooks::Place::BeforeQuit
        }
        fn preflight(&self, _: &super::super::plan::Plan) -> Result<(), String> {
            Ok(())
        }
        fn apply(&self, _: &super::super::plan::Plan) -> Result<(String, serde_json::Value), String> {
            Ok((String::new(), serde_json::Value::Null))
        }
        fn undo(&self, _: &super::super::plan::Plan, _: &serde_json::Value) -> Result<(), String> {
            Ok(())
        }
    }

    /// A Mac takeover without the receiver's two steps refuses: the vault
    /// key would not come over and K5 couldn't open the moved vault.
    #[test]
    fn a_mac_takeover_needs_the_receiver_steps() {
        assert!(mac_hooks_complete(&[]).is_err());
        assert!(mac_hooks_complete(&[&Named("receive-handover")]).unwrap_err().contains("write-vault-key"));
        assert!(mac_hooks_complete(&[&Named("receive-handover"), &Named("write-vault-key")]).unwrap_err().contains("app-reads-handover"));
        assert!(mac_hooks_complete(&[&Named("receive-handover"), &Named("write-vault-key"), &Named("app-reads-handover")]).is_ok());
    }
}
