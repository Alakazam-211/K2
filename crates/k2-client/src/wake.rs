//! macOS launchd plist generation + install/uninstall helpers.
//!
//! The persistent-agents feature puts k2-daemon under launchd so the
//! process runs in the background regardless of whether the Tauri app is
//! open, survives crashes via `KeepAlive: true`, and can (optionally)
//! wake the system from sleep on a scheduled interval to fire heartbeats
//! while the laptop lid is closed.
//!
//! This module owns the user LaunchAgents this process writes:
//!
//! 1. **Daemon agent** (`dev.k2.daemon`): always-on. `RunAtLoad:
//!    true` + `KeepAlive: true`. launchd starts it on user login and
//!    restarts it on crash.
//! 2. **Heartbeat agent** (`dev.k2.heartbeat`, already in the
//!    codebase): fires every N minutes (user-configurable). When the
//!    wake-to-run setting is on, `Wake: true` makes launchd actually
//!    wake a sleeping machine to run it. This is how Time Machine
//!    handles battery-powered hourly backups.
//! 3. **Menu-bar helper** (`dev.k2.menubar`): macOS status item for this
//!    Mac's daemon. Own label. Any quit of the daemon (its Quit daemon,
//!    `k2 daemon stop`, the red close with the server off) unloads this
//!    label too (`unload -w`, from the daemon's shutdown and the helper);
//!    restarts leave it. Opening K2 loads both again ([`ensure_loaded`]
//!    uses `load -w`, which undoes the `-w`).
//!
//! Scope for this module: plist XML generation + file writes + launchctl
//! invocation. The orchestration ("on first launch of 0.33.0, install
//! the daemon plist") is a `code_migrations` row wired up separately.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// LaunchAgent label for the macOS menu-bar helper. Not `dev.k2.daemon`.
pub const MENU_BAR_HELPER_LABEL: &str = crate::brand::ids::LAUNCHD_MENUBAR;

/// Binary name staged to `~/.k2/bin/` and named in the helper plist.
pub const MENU_BAR_HELPER_BIN: &str = "k2-menubar";

/// Where user-scope launchd agents live on macOS.
pub fn launch_agents_dir() -> Option<PathBuf> {
    crate::paths::home_dir().map(|h| h.join("Library/LaunchAgents"))
}

/// Describes the k2-daemon plist. Exposed as a builder so the Tauri
/// app (or a future `k2 daemon install` CLI subcommand) can compose
/// the config from user settings without this module knowing about
/// Settings.
#[derive(Debug, Clone)]
pub struct DaemonPlist {
    /// Reverse-DNS identifier. Matches the plist filename: `<label>.plist`.
    pub label: String,
    /// Absolute path to the k2-daemon binary.
    pub program: PathBuf,
    /// Additional arguments passed to the binary after `program`.
    pub args: Vec<String>,
    /// `RunAtLoad: true` starts the daemon on user login.
    pub run_at_load: bool,
    /// `KeepAlive: true` tells launchd to restart the daemon on crash.
    pub keep_alive: bool,
    /// Where to redirect stderr (`daemon.stderr.log` in [`service_log_dir`]).
    pub stderr_path: PathBuf,
    /// Where to redirect stdout (`daemon.stdout.log` in [`service_log_dir`]).
    pub stdout_path: PathBuf,
}

/// The folder of the service manager's log files (`daemon.stderr.log`,
/// `daemon.stdout.log`, `menubar.*.log`): launchd's `StandardErrorPath`
/// and `StandardOutPath`, which launchd opens (making a missing folder)
/// before the program runs.
///
/// On a Mac, in every brand but k2, they sit outside both data homes:
/// `~/Library/Logs/<bundle id>`. A log path inside the home made `~/.k5`
/// at K5's daemon's spawn, before that daemon moved `~/.k2` there during
/// K2's switch, so the move refused with both homes real (0.47.2, 12-09).
/// Brand k2 keeps them in its home, as fielded. With the home override set
/// (rigs, tests) they stay in that home. On Linux (a package unit's files)
/// K5's are outside both homes too ([`linux_log_dir_in`], 0.47.5); every
/// other build's in the home as before.
pub fn service_log_dir() -> Option<PathBuf> {
    match crate::paths::home_override() {
        Some(over) => Some(over),
        None => crate::paths::home_dir().map(|h| service_log_dir_in(&h)),
    }
}

/// [`service_log_dir`] for the user home `user_home`, no override (the
/// takeover's plan names its home from the user record).
pub fn service_log_dir_in(user_home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        return launchd_log_dir_in(user_home);
    }
    if cfg!(target_os = "linux") && k2_brand::bridge::RECEIVE {
        return linux_log_dir_in(user_home);
    }
    crate::paths::k2_home_from(None, || Some(user_home.to_path_buf()))
        .ok()
        .flatten()
        .unwrap_or_else(|| crate::paths::home_in_use(user_home))
}

/// The Mac rule of [`service_log_dir_in`], on any OS (the takeover's Mac
/// plan is built and tested everywhere): `~/Library/Logs/<bundle id>`,
/// brand k2's `~/.k2` as fielded.
pub fn launchd_log_dir_in(user_home: &Path) -> PathBuf {
    if launchd_logs_in_home() {
        return crate::paths::k2_home_in(user_home);
    }
    user_home.join("Library").join("Logs").join(crate::brand::ids::APP)
}

/// Brand k2 keeps its launchd logs in its home, as fielded; every other
/// brand's are outside both homes, in a folder the installer makes.
pub fn launchd_logs_in_home() -> bool {
    crate::brand::BRAND_ID == k2_brand::bridge::SERVE_BRAND
}

/// K5's package unit's log folder on Linux, outside both homes:
/// `~/.local/state/<bundle id>/logs` (packaging/linux-brand.py writes it
/// into the unit). systemd opens the files before the daemon runs, so in
/// `~/.k2` they made that folder on a computer that never had K2.
pub fn linux_log_dir_in(user_home: &Path) -> PathBuf {
    user_home.join(".local").join("state").join(crate::brand::ids::APP).join("logs")
}

/// Make `dir` (and its missing parents) 0700 where it is made; a folder
/// already there keeps its mode (a home is the owner's alone already).
pub fn make_private_dir(dir: &Path) -> Result<(), String> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir).map_err(|e| format!("create {}: {e}", dir.display()))
}

/// Where a reader looks for the service manager's log `name`:
/// [`service_log_dir`] first, then the data home (a job file written
/// before 0.47.3 names the home, and the app keeps a job file whose
/// program is right). Each place once.
pub fn service_log_paths(name: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in [service_log_dir(), crate::paths::k2_home_opt()].into_iter().flatten() {
        let p = dir.join(name);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// The log `name` a reader shows: the first of [`service_log_paths`] that
/// is a file, else the current place.
pub fn service_log_path(name: &str) -> Option<PathBuf> {
    let paths = service_log_paths(name);
    paths.iter().find(|p| p.is_file()).cloned().or_else(|| paths.into_iter().next())
}

impl DaemonPlist {
    /// Canonical config: k2-daemon, always-on, logs in
    /// [`service_log_dir`] (never inside a home a move renames).
    pub fn canonical(program: PathBuf) -> Self {
        Self::canonical_logs_in(program, service_log_dir().unwrap_or_else(|| PathBuf::from(".")))
    }

    /// [`Self::canonical`] with its logs in `log_dir`.
    pub fn canonical_logs_in(program: PathBuf, log_dir: PathBuf) -> Self {
        Self {
            label: crate::brand::ids::LAUNCHD_DAEMON.to_string(),
            program,
            args: vec![],
            run_at_load: true,
            keep_alive: true,
            stderr_path: log_dir.join("daemon.stderr.log"),
            stdout_path: log_dir.join("daemon.stdout.log"),
        }
    }

    /// Menu-bar helper plist. `program` is the staged `~/.k2/bin/k2-menubar`
    /// copy, never a path inside `K2.app/Contents/MacOS` (that bundle id is
    /// `dev.k2.app`). `RunAtLoad` so login shows the icon without opening
    /// the window. The helper's Quit daemon unloads this label after the
    /// daemon's, so `KeepAlive` does not bring the icon back.
    pub fn menu_bar_helper(program: PathBuf) -> Self {
        let k2_dir = service_log_dir().unwrap_or_else(|| PathBuf::from("."));
        Self {
            label: MENU_BAR_HELPER_LABEL.to_string(),
            program,
            args: vec![],
            run_at_load: true,
            keep_alive: true,
            stderr_path: k2_dir.join("menubar.stderr.log"),
            stdout_path: k2_dir.join("menubar.stdout.log"),
        }
    }

    /// Emit the plist as an XML string. Validates via `plutil -lint` in
    /// the unit test below.
    pub fn to_xml(&self) -> String {
        let mut program_args = format!(
            "        <string>{}</string>\n",
            xml_escape(self.program.to_string_lossy().as_ref())
        );
        for arg in &self.args {
            program_args.push_str(&format!(
                "        <string>{}</string>\n",
                xml_escape(arg)
            ));
        }
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{program_args}    </array>
    <key>RunAtLoad</key>
    <{run_at_load}/>
    <key>KeepAlive</key>
    <{keep_alive}/>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardErrorPath</key>
    <string>{stderr}</string>
    <key>StandardOutPath</key>
    <string>{stdout}</string>
</dict>
</plist>
"#,
            label = xml_escape(&self.label),
            program_args = program_args,
            run_at_load = if self.run_at_load { "true" } else { "false" },
            keep_alive = if self.keep_alive { "true" } else { "false" },
            stderr = xml_escape(self.stderr_path.to_string_lossy().as_ref()),
            stdout = xml_escape(self.stdout_path.to_string_lossy().as_ref()),
        )
    }

    /// Target plist path under `~/Library/LaunchAgents/`.
    pub fn plist_path(&self) -> Option<PathBuf> {
        launch_agents_dir().map(|d| d.join(format!("{}.plist", self.label)))
    }

    /// Write the plist XML to disk with 0644 permissions. Parent
    /// directory is created if missing. Idempotent — existing file is
    /// overwritten.
    pub fn write(&self) -> Result<PathBuf, String> {
        let target = self
            .plist_path()
            .ok_or_else(|| "cannot locate ~/Library/LaunchAgents".to_string())?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        // The logs' folder, made here (0700) rather than by launchd.
        for log in [&self.stderr_path, &self.stdout_path] {
            if let Some(dir) = log.parent() {
                make_private_dir(dir)?;
            }
        }
        let mut f = fs::File::create(&target)
            .map_err(|e| format!("create {}: {e}", target.display()))?;
        f.write_all(self.to_xml().as_bytes())
            .map_err(|e| format!("write {}: {e}", target.display()))?;
        Ok(target)
    }
}

/// Arguments for [`launchctl_load`]. `-w` clears a disabled state left by
/// `launchctl unload -w` (the menu-bar Quit daemon, the red-close stop),
/// so opening K2 starts a job that was quit that way.
pub fn launchctl_load_args(plist_path: &std::path::Path) -> Vec<std::ffi::OsString> {
    vec!["load".into(), "-w".into(), plist_path.as_os_str().to_owned()]
}

/// `launchctl load -w <plist>`. `-w` persists the enable state so the
/// agent survives login cycles. Returns stderr on non-zero exit for
/// caller to surface.
pub fn launchctl_load(plist_path: &std::path::Path) -> Result<(), String> {
    let out = crate::bg_proc::command("launchctl")
        .args(launchctl_load_args(plist_path))
        .output()
        .map_err(|e| format!("launchctl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "launchctl load failed (exit {}): {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim(),
        ));
    }
    Ok(())
}

/// k2-ptyd (PRD prd-k2-ptyd-v1 §7.6, L2): write the stop intent
/// `<k2_home>/run/stop-intent.json` (0600, temp + rename) before stopping
/// the daemon through launchd, so the daemon knows the SIGTERM is a STOP
/// (end its agents), not a restart. Honoured for 120 s, deleted on read.
#[cfg(unix)]
pub fn write_stop_intent(k2_home: &std::path::Path, by: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = k2_home.join("run");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("create {}: {e}", dir.display()))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join("stop-intent.json");
    let tmp = dir.join(format!("stop-intent.json.tmp.{}", std::process::id()));
    let body = format!("{{\"by\":\"{by}\",\"at\":{now},\"nonce\":\"{}-{now}\"}}", std::process::id());
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("open {}: {e}", tmp.display()))?;
    f.write_all(body.as_bytes()).map_err(|e| format!("write intent: {e}"))?;
    f.sync_all().map_err(|e| format!("sync intent: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename intent: {e}"))?;
    Ok(path)
}

/// `launchctl unload -w <plist>`. Safe to call on a non-loaded plist
/// (launchctl returns 0 or a harmless "service not found" message).
pub fn launchctl_unload(plist_path: &PathBuf) -> Result<(), String> {
    let out = crate::bg_proc::command("launchctl")
        .arg("unload")
        .arg("-w")
        .arg(plist_path)
        .output()
        .map_err(|e| format!("launchctl: {e}"))?;
    if !out.status.success() {
        // unload on non-existent label prints to stderr with non-zero
        // exit; treat that as OK for idempotent uninstalls.
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("Could not find") || stderr.contains("No such") {
            return Ok(());
        }
        return Err(format!(
            "launchctl unload failed (exit {}): {}",
            out.status.code().unwrap_or(-1),
            stderr.trim(),
        ));
    }
    Ok(())
}

/// Install: write the plist + load it. Idempotent — if a plist with
/// the same label is already loaded (e.g. user upgrading over an
/// existing 0.33.x install, or rolling back + re-installing), we
/// best-effort unload first so `launchctl load -w` doesn't fail with
/// "already loaded." The unload's own errors are swallowed because a
/// fresh-install `unload` call on a non-existent label is a harmless
/// no-op (launchctl_unload treats that case as Ok).
pub fn install(plist: &DaemonPlist) -> Result<PathBuf, String> {
    let target = plist.write()?;
    // Best-effort unload of any stale plist already claiming this
    // label. Ignored on fresh installs.
    let _ = launchctl_unload(&target);
    launchctl_load(&target)?;
    Ok(target)
}

/// Outcome of [`ensure_loaded`] — lets the caller log/report whether
/// the daemon was already alive, freshly loaded, or not installed yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadOutcome {
    /// Plist file does not exist on disk. Caller needs to run
    /// [`install`] (or the install migration) first.
    NotInstalled,
    /// Plist was already loaded in launchctl when we checked. No-op.
    AlreadyLoaded,
    /// Plist existed on disk but wasn't loaded; we just loaded it.
    Loaded,
}

/// Idempotent "make sure the daemon is loaded" check. Safe to call on
/// every Tauri launch: if the daemon is already alive we do nothing,
/// if the plist exists but isn't loaded we load it, and if the plist
/// file is missing we report that so the install migration can run.
///
/// Used to auto-start the daemon on every Tauri launch regardless of
/// the "Keep server running when window is closed" toggle — so a user
/// who red-buttoned with toggle-OFF (which unloads the daemon) gets
/// the daemon back automatically on next app launch.
pub fn ensure_loaded(plist: &DaemonPlist) -> Result<LoadOutcome, String> {
    let target = plist
        .plist_path()
        .ok_or_else(|| "cannot locate ~/Library/LaunchAgents".to_string())?;
    if !target.exists() {
        return Ok(LoadOutcome::NotInstalled);
    }
    // `launchctl list <label>` exits 0 if the service is loaded (even
    // if not currently running), non-zero otherwise. Cheapest way to
    // check without racing the plist.
    let out = crate::bg_proc::command("launchctl")
        .arg("list")
        .arg(&plist.label)
        .output()
        .map_err(|e| format!("launchctl list: {e}"))?;
    if out.status.success() {
        return Ok(LoadOutcome::AlreadyLoaded);
    }
    launchctl_load(&target)?;
    Ok(LoadOutcome::Loaded)
}

/// Uninstall: unload + remove the plist file. Safe to call on a fresh
/// system (no plist yet).
pub fn uninstall(plist: &DaemonPlist) -> Result<(), String> {
    let target = plist
        .plist_path()
        .ok_or_else(|| "cannot locate ~/Library/LaunchAgents".to_string())?;
    if target.exists() {
        // Ignore unload errors — we want to get to the file-delete
        // step even if launchctl was unhappy.
        let _ = launchctl_unload(&target);
        fs::remove_file(&target).map_err(|e| format!("remove {}: {e}", target.display()))?;
    }
    Ok(())
}

/// Escape XML special characters in plist string values. Minimal — we
/// don't touch quote marks since they're only a problem in attribute
/// values.
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DaemonPlist {
        DaemonPlist {
            label: "dev.k2.test-daemon".to_string(),
            program: PathBuf::from("/Applications/K2SO.app/Contents/MacOS/k2so-daemon"),
            args: vec![],
            run_at_load: true,
            keep_alive: true,
            stderr_path: PathBuf::from("/tmp/daemon.err"),
            stdout_path: PathBuf::from("/tmp/daemon.out"),
        }
    }

    #[test]
    fn plist_contains_required_keys() {
        let xml = sample().to_xml();
        for key in &[
            "<key>Label</key>",
            "<key>ProgramArguments</key>",
            "<key>RunAtLoad</key>",
            "<key>KeepAlive</key>",
            "<key>ProcessType</key>",
            "<key>StandardErrorPath</key>",
            "<key>StandardOutPath</key>",
        ] {
            assert!(xml.contains(key), "plist missing required {key}\n{xml}");
        }
        assert!(xml.contains("<string>dev.k2.test-daemon</string>"));
        assert!(xml.contains("<true/>"));
        // ProcessType Interactive gives the daemon's child processes
        // (spawned PTY shells + Claude) the same priority Tauri's
        // foreground app enjoys. Before this, the daemon was
        // Background — Claude startup in Kessel took 3s vs 1s in
        // Alacritty purely from priority starvation on fork/exec.
        assert!(xml.contains("<string>Interactive</string>"));
    }

    #[test]
    fn plist_program_arg_includes_full_path() {
        let xml = sample().to_xml();
        assert!(
            xml.contains("<string>/Applications/K2SO.app/Contents/MacOS/k2so-daemon</string>"),
            "program path missing: {xml}"
        );
    }

    #[test]
    fn plist_escapes_xml_special_chars_in_paths() {
        let mut p = sample();
        p.program = PathBuf::from("/tmp/has<weird>&stuff/bin");
        let xml = p.to_xml();
        assert!(xml.contains("&lt;weird&gt;&amp;stuff"), "missing escapes: {xml}");
        assert!(!xml.contains("<weird>"), "raw angle brackets leaked: {xml}");
    }

    #[test]
    fn canonical_uses_expected_label_and_log_paths() {
        let p = DaemonPlist::canonical(PathBuf::from("/opt/k2so-daemon"));
        assert_eq!(p.label, crate::brand::k2_or("dev.k2.daemon", || crate::brand::own_label("daemon")));
        assert!(p.run_at_load);
        assert!(p.keep_alive);
        assert_logs_in_the_home(&p, "daemon");
    }

    #[test]
    fn menu_bar_helper_is_its_own_agent() {
        let program = PathBuf::from("/Users/x/.k2/bin/k2-menubar");
        let p = DaemonPlist::menu_bar_helper(program.clone());
        assert_eq!(p.label, MENU_BAR_HELPER_LABEL);
        assert_eq!(p.label, crate::brand::k2_or("dev.k2.menubar", || crate::brand::own_label("menubar")));
        assert_ne!(p.label, crate::brand::k2_or("dev.k2.daemon", || crate::brand::own_label("daemon")));
        assert!(p.run_at_load);
        assert!(p.keep_alive);
        assert_eq!(p.program, program);
        let xml = p.to_xml();
        assert!(xml.contains(&format!("<string>{}</string>", crate::brand::k2_or("dev.k2.menubar", || crate::brand::own_label("menubar")))), "{xml}");
        assert!(
            xml.contains("<string>/Users/x/.k2/bin/k2-menubar</string>"),
            "{xml}"
        );
        assert!(xml.contains("<key>RunAtLoad</key>"), "{xml}");
        assert!(xml.contains("<true/>"), "{xml}");
        let path = p.plist_path().expect("LaunchAgents dir");
        assert!(
            path.ends_with(format!("Library/LaunchAgents/{}.plist", crate::brand::k2_or("dev.k2.menubar", || crate::brand::own_label("menubar")))),
            "{path:?}"
        );
        assert_logs_in_the_home(&p, "menubar");
    }

    /// `<stem>.stderr.log` and `<stem>.stdout.log` sit in
    /// [`service_log_dir`]: brand k2 pins today's `.k2/` as before; any
    /// other brand on a Mac puts them outside both homes.
    fn assert_logs_in_the_home(p: &DaemonPlist, stem: &str) {
        let (err, out) = (format!("{stem}.stderr.log"), format!("{stem}.stdout.log"));
        if crate::brand::BRAND_ID == "k2" {
            assert!(p.stderr_path.ends_with(format!(".k2/{err}")), "{:?}", p.stderr_path);
            assert!(p.stdout_path.ends_with(format!(".k2/{out}")), "{:?}", p.stdout_path);
        } else {
            let dir = service_log_dir().expect("a test has a home");
            assert_eq!(p.stderr_path, dir.join(&err));
            assert_eq!(p.stdout_path, dir.join(&out));
        }
    }

    /// 0.47.3 (the 12-09 switch): on a Mac a brand-k5 job's logs are never
    /// inside `~/.k2` or `~/.k5`, so launchd can't make `~/.k5` before
    /// K5's daemon moves the home there. Brand k2 keeps its home's.
    #[test]
    fn a_macs_job_logs_sit_outside_both_homes_except_brand_k2s() {
        let user = Path::new("/Users/p");
        let dir = launchd_log_dir_in(user);
        let p = DaemonPlist::canonical_logs_in(PathBuf::from("/opt/d"), dir.clone());
        let (k2, k5) = (user.join(".k2"), crate::paths::k5_home_in(user));
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(dir, k2);
        } else {
            assert_eq!(dir, user.join("Library/Logs").join(crate::brand::ids::APP));
            for log in [&p.stderr_path, &p.stdout_path] {
                assert!(!log.starts_with(&k2) && !log.starts_with(&k5), "{log:?}");
            }
        }
        if cfg!(target_os = "macos") {
            assert_eq!(service_log_dir_in(user), dir, "a Mac's service logs follow the launchd rule");
        }
    }

    /// K5's Linux package unit logs where the readers look, and neither it
    /// nor the unit before it names a home (built from the packaging script).
    #[test]
    fn k5s_linux_unit_logs_outside_both_homes() {
        let user = Path::new("/home/p");
        if k2_brand::bridge::RECEIVE {
            assert_eq!(linux_log_dir_in(user), user.join(".local/state/dev.k5.app/logs"));
        }
        if cfg!(target_os = "linux") {
            let want = if k2_brand::bridge::RECEIVE { linux_log_dir_in(user) } else { crate::paths::home_in_use(user) };
            assert_eq!(service_log_dir_in(user), want);
        }
    }

    /// The logs' folder is made 0700 by the plist's writer, not by launchd.
    #[cfg(unix)]
    #[test]
    fn the_logs_folder_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("k5-logs-{}", uuid::Uuid::new_v4()));
        let dir = base.join("Library/Logs/dev.k5.app");
        make_private_dir(&dir).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        make_private_dir(&dir).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn load_uses_w_so_a_quit_job_comes_back() {
        let plist = PathBuf::from("/Users/x/Library/LaunchAgents/dev.k2.menubar.plist");
        let args: Vec<String> = launchctl_load_args(&plist)
            .into_iter()
            .map(|a| a.into_string().expect("utf-8 arg"))
            .collect();
        assert_eq!(
            args,
            vec![
                "load".to_string(),
                "-w".to_string(),
                "/Users/x/Library/LaunchAgents/dev.k2.menubar.plist".to_string(),
            ]
        );
    }

    #[test]
    fn plutil_lints_canonical_plist() {
        // Optional: skip this test if plutil isn't on PATH (unlikely on
        // macOS CI but keeps the suite portable).
        let plutil_exists = crate::bg_proc::command("which")
            .arg("plutil")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !plutil_exists {
            eprintln!("plutil not available; skipping lint assertion");
            return;
        }

        let tmp_plist = std::env::temp_dir().join(format!(
            "k2so-wake-test-{}.plist",
            uuid::Uuid::new_v4()
        ));
        let p = DaemonPlist::canonical(PathBuf::from("/opt/k2so-daemon"));
        fs::write(&tmp_plist, p.to_xml()).expect("write plist");

        let out = crate::bg_proc::command("plutil")
            .arg("-lint")
            .arg(&tmp_plist)
            .output()
            .expect("run plutil");
        let _ = fs::remove_file(&tmp_plist);
        assert!(
            out.status.success(),
            "plutil -lint rejected plist: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
