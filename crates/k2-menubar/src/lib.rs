//! Status and quit logic for the macOS menu-bar helper.
//!
//! Running is a non-zero pid from `launchctl print gui/<uid>/dev.k2.daemon`
//! AND an HTTP 2xx from loopback `/boot-status`. No token. Quit unloads
//! `~/Library/LaunchAgents/dev.k2.daemon.plist`, then this helper's own
//! `dev.k2.menubar.plist` (so launchd's KeepAlive does not bring the icon
//! back), and the helper exits. Opening K2 loads both again. The daemon
//! also unloads `dev.k2.menubar` on any quit (k2-daemon `daemon_stop`), so
//! the icon goes when the daemon is quit some other way; this helper still
//! does it itself for when the daemon was not running.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::time::Duration;

/// How often the helper re-checks launchd and `/boot-status`.
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// The daemon's LaunchAgent: the brand's (`dev.k2.daemon` in brand/k2).
pub const DAEMON_LABEL: &str = k2_brand::ids::LAUNCHD_DAEMON;
/// This helper's own LaunchAgent (written by the desktop app): the
/// brand's (`dev.k2.menubar` in brand/k2).
pub const HELPER_LABEL: &str = k2_brand::ids::LAUNCHD_MENUBAR;
/// The K2 home folder's name under the user home: the brand's
/// (`k2_brand::machine::HOME_DIR_NAME`, the value k2-client reads too).
pub const K2_HOME_DIR_NAME: &str = k2_brand::machine::HOME_DIR_NAME;
pub const STATUS_RUNNING: &str = "Daemon: Running";
pub const STATUS_NOT_RUNNING: &str = "Daemon: Not running";
pub const QUIT_LABEL: &str = "Quit daemon";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DaemonState {
    Running,
    NotRunning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootStatus {
    Http(u16),
    Unreachable,
}

impl BootStatus {
    pub fn is_2xx(self) -> bool {
        matches!(self, BootStatus::Http(code) if (200..300).contains(&code))
    }
}

pub fn status_label(state: DaemonState) -> &'static str {
    match state {
        DaemonState::Running => STATUS_RUNNING,
        DaemonState::NotRunning => STATUS_NOT_RUNNING,
    }
}

/// `launchctl print` target. Not `launchctl list` — list exits 0 when the
/// job is loaded with no pid.
pub fn launchctl_print_target(uid: u32) -> String {
    format!("gui/{uid}/{DAEMON_LABEL}")
}

pub fn launchctl_print_argv(uid: u32) -> Vec<String> {
    vec!["print".to_string(), launchctl_print_target(uid)]
}

/// First `pid = N` line. `None` when launchd did not print a pid.
/// A zero pid is returned as `Some(0)` and is not Running.
pub fn pid_from_launchctl_print(stdout: &str) -> Option<u32> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("pid") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let token = rest.split_whitespace().next().unwrap_or("");
        if let Ok(pid) = token.parse::<u32>() {
            return Some(pid);
        }
    }
    None
}

pub fn is_running(print_stdout: &str, boot: BootStatus) -> bool {
    match pid_from_launchctl_print(print_stdout) {
        Some(pid) if pid != 0 => boot.is_2xx(),
        _ => false,
    }
}

pub fn classify(print_stdout: &str, boot: BootStatus) -> DaemonState {
    if is_running(print_stdout, boot) {
        DaemonState::Running
    } else {
        DaemonState::NotRunning
    }
}

pub fn read_daemon_port(contents: &str) -> Option<u16> {
    let port: u16 = contents.trim().parse().ok()?;
    if port == 0 {
        None
    } else {
        Some(port)
    }
}

/// Request line for the probe. Loopback `/boot-status` only, no token header.
pub fn boot_status_request(port: u16) -> String {
    format!(
        "GET /boot-status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept: */*\r\n\r\n"
    )
}

pub fn http_status_code(prefix: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(prefix).ok()?;
    let line = text.split(['\r', '\n']).next()?;
    let mut parts = line.split_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/") {
        return None;
    }
    parts.next()?.parse().ok()
}

pub fn fetch_boot_status(port: u16, timeout: Duration) -> BootStatus {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => stream,
        Err(_) => return BootStatus::Unreachable,
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if stream
        .write_all(boot_status_request(port).as_bytes())
        .is_err()
    {
        return BootStatus::Unreachable;
    }
    let mut buf = [0u8; 128];
    let mut filled = 0usize;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => {
                filled += n;
                if http_status_code(&buf[..filled]).is_some()
                    && buf[..filled].windows(2).any(|w| w == b"\r\n")
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    match http_status_code(&buf[..filled]) {
        Some(code) => BootStatus::Http(code),
        None => BootStatus::Unreachable,
    }
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
}

/// The home this build's daemon uses: the folder this helper was staged in
/// (`<home>/bin/k2-menubar`), when that is one of the two names a home has
/// ([`K2_HOME_DIR_NAME`], or K5's own [`k2_brand::bridge::OWN_HOME`] in a
/// build that can have one). From anywhere else (a dev run) the home by its
/// name, as before. K5 beside K2 so reads its own daemon's port, and its
/// "Quit daemon" never leaves a note in K2's home.
pub fn home_of_helper(exe: Option<&Path>, user_home: &Path) -> PathBuf {
    let staged = exe.and_then(|e| e.parent()).filter(|bin| bin.file_name().is_some_and(|n| n == "bin")).and_then(Path::parent);
    if let Some(home) = staged {
        let named = |n: &str| home.file_name().is_some_and(|f| f == n);
        if named(K2_HOME_DIR_NAME) || (k2_brand::bridge::RECEIVE && named(k2_brand::bridge::OWN_HOME)) {
            return home.to_path_buf();
        }
    }
    user_home.join(K2_HOME_DIR_NAME)
}

fn k2_home() -> Option<PathBuf> {
    home_dir().map(|h| home_of_helper(std::env::current_exe().ok().as_deref(), &h))
}

pub fn daemon_plist_path() -> Option<PathBuf> {
    home_dir().map(|home| daemon_plist_path_under(&home))
}

pub fn daemon_plist_path_under(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{DAEMON_LABEL}.plist"))
}

pub fn helper_plist_path() -> Option<PathBuf> {
    home_dir().map(|home| helper_plist_path_under(&home))
}

pub fn helper_plist_path_under(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{HELPER_LABEL}.plist"))
}

/// `launchctl unload -w <plist>`: stops the job and keeps it from starting
/// at login. `launchctl load -w` (the desktop app's start path) undoes it.
pub fn unload_launchctl_args(plist: &Path) -> Vec<String> {
    vec![
        "unload".to_string(),
        "-w".to_string(),
        plist.display().to_string(),
    ]
}

/// Already stopped (`Could not find` / `No such`, or the plist is gone)
/// is success.
pub fn unload_succeeded(exit_ok: bool, stderr: &str) -> bool {
    exit_ok || stderr.contains("Could not find") || stderr.contains("No such")
}

/// Unload `dev.k2.daemon`. Missing plist and already-stopped are `Ok`.
/// Does not touch `dev.k2.menubar`; the caller retires the helper after
/// this returns `Ok` (see [`retire_helper`]).
///
/// k2-ptyd (PRD prd-k2-ptyd-v1 L2, P53): "Quit daemon" ENDS the agents,
/// unlike a restart. launchd's SIGTERM looks the same for both, so a stop
/// intent is written first; the daemon reads it at shutdown. This helper
/// has no token or HTTP client by design, hence the file.
#[cfg(unix)]
pub fn quit_daemon() -> Result<(), String> {
    let Some(path) = daemon_plist_path() else {
        return Err("home directory unavailable".to_string());
    };
    if path.exists() {
        if let Some(home) = k2_home() {
            if let Err(e) = write_stop_intent(&home, "menubar", unix_now()) {
                eprintln!("[k2-menubar] stop intent not written ({e}); the daemon will keep its agents");
            }
        }
    }
    quit_daemon_plist(&path)
}

/// `<k2_home>/run/stop-intent.json` (0600, temp + rename):
/// `{"by":…,"at":<unix secs>,"nonce":…}`. Honoured by the daemon for
/// 120 s and deleted on read.
#[cfg(unix)]
pub fn write_stop_intent(k2_home: &Path, by: &str, now: u64) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = k2_home.join("run");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let path = dir.join("stop-intent.json");
    let tmp = dir.join(format!("stop-intent.json.tmp.{}", std::process::id()));
    {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        write!(f, "{{\"by\":\"{by}\",\"at\":{now},\"nonce\":\"{}-{now}\"}}", std::process::id())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

#[cfg(unix)]
fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// launchctl runs in its own process group: the daemon's quit unloads this
/// helper too, and launchd then ends the helper's process group, which
/// must not cut this unload short.
#[cfg(unix)]
pub fn quit_daemon_plist(path: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    if !path.exists() {
        return Ok(());
    }
    let args = unload_launchctl_args(path);
    let output = Command::new("launchctl")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .process_group(0)
        .output()
        .map_err(|e| format!("launchctl: {e}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if unload_succeeded(output.status.success(), &stderr) {
        return Ok(());
    }
    Err(format!(
        "launchctl unload failed (exit {}): {}",
        output.status.code().unwrap_or(-1),
        stderr.trim()
    ))
}

/// After a successful daemon quit: unload this helper's own LaunchAgent
/// (`unload -w`, so KeepAlive does not relaunch the icon and login does not
/// start it). A missing plist or a job that is not loaded is `Ok`: nothing
/// would bring the helper back, so it can just exit.
///
/// launchd answers the unload by sending SIGTERM to this process, and on a
/// job's exit it also kills the rest of the job's process group. So
/// launchctl runs in its own process group and finishes the unload even
/// when this process is ended first.
#[cfg(unix)]
pub fn retire_helper() -> Result<(), String> {
    let Some(path) = helper_plist_path() else {
        return Ok(());
    };
    quit_helper_plist(&path)
}

#[cfg(unix)]
pub fn quit_helper_plist(path: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    if !path.exists() {
        return Ok(());
    }
    let args = unload_launchctl_args(path);
    let output = Command::new("launchctl")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .process_group(0)
        .output()
        .map_err(|e| format!("launchctl: {e}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if unload_succeeded(output.status.success(), &stderr) {
        return Ok(());
    }
    Err(format!(
        "launchctl unload {HELPER_LABEL} failed (exit {}): {}",
        output.status.code().unwrap_or(-1),
        stderr.trim()
    ))
}

#[cfg(unix)]
fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

#[cfg(unix)]
pub fn launchctl_print_stdout(uid: u32) -> String {
    let argv = launchctl_print_argv(uid);
    Command::new("launchctl")
        .args(&argv)
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default()
}

/// This Mac only: pid from `launchctl print` and loopback `/boot-status`.
#[cfg(unix)]
pub fn probe_live() -> DaemonState {
    let print_stdout = launchctl_print_stdout(current_uid());
    let port = k2_home()
        .and_then(|home| std::fs::read_to_string(home.join("daemon.port")).ok())
        .as_deref()
        .and_then(read_daemon_port);
    let boot = match port {
        Some(port) => fetch_boot_status(port, Duration::from_secs(2)),
        None => BootStatus::Unreachable,
    };
    classify(&print_stdout, boot)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The launchd labels' prefix as a literal for our brands (`dev.k2` in
    /// brand k2, `dev.k5` in brand k5: made from the bundle id); a
    /// partner brand's is its own.
    fn prefix() -> &'static str {
        match k2_brand::BRAND_ID {
            "k2" => "dev.k2",
            "k5" => "dev.k5",
            _ => k2_brand::ids::PREFIX,
        }
    }

    const PRINT_RUNNING: &str = "\
gui/501/dev.k2.daemon = {\n\
\tstate = running\n\
\tpid = 86342\n\
\tlast exit code = 0\n\
}\n";

    /// P53: the intent the daemon reads at shutdown (same shape as
    /// `k2_daemon::daemon_stop::intent_fresh` parses).
    #[cfg(unix)]
    /// The helper works for the home it is staged in. K5's own `~/.k5`
    /// counts only in K5's build.
    #[test]
    fn the_helper_uses_the_home_it_is_staged_in() {
        let user = Path::new("/Users/someone");
        let by_name = user.join(K2_HOME_DIR_NAME);
        let own = user.join(k2_brand::bridge::OWN_HOME);
        let of = |p: PathBuf| home_of_helper(Some(&p), user);
        assert_eq!(of(by_name.join("bin/k2-menubar")), by_name);
        assert_eq!(of(own.join("bin/k2-menubar")), if k2_brand::bridge::RECEIVE { own } else { by_name.clone() });
        for elsewhere in ["/x/target/debug/k2-menubar", "/usr/local/bin/k2-menubar", "/k2-menubar"] {
            assert_eq!(of(elsewhere.into()), by_name, "{elsewhere}");
        }
        assert_eq!(home_of_helper(None, user), by_name);
    }

    #[test]
    fn stop_intent_is_private_and_well_formed() {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("k2-menubar-intent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let p = write_stop_intent(&home, "menubar", 1_700_000_000).expect("write intent");
        assert_eq!(p, home.join("run").join("stop-intent.json"));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        let body = std::fs::read_to_string(&p).unwrap();
        assert!(body.starts_with("{\"by\":\"menubar\",\"at\":1700000000,\"nonce\":\""), "{body}");
        assert!(body.ends_with("\"}"), "{body}");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn running_requires_nonzero_pid_and_boot_status_2xx() {
        assert_eq!(
            classify(PRINT_RUNNING, BootStatus::Http(200)),
            DaemonState::Running
        );
        assert_eq!(
            classify(PRINT_RUNNING, BootStatus::Http(204)),
            DaemonState::Running
        );
        assert_eq!(
            classify(PRINT_RUNNING, BootStatus::Http(299)),
            DaemonState::Running
        );
        assert_eq!(status_label(DaemonState::Running), "Daemon: Running");
    }

    #[test]
    fn each_failure_alone_is_not_running() {
        assert_eq!(
            classify(PRINT_RUNNING, BootStatus::Http(503)),
            DaemonState::NotRunning
        );
        assert_eq!(
            classify(PRINT_RUNNING, BootStatus::Http(403)),
            DaemonState::NotRunning
        );
        assert_eq!(
            classify(PRINT_RUNNING, BootStatus::Unreachable),
            DaemonState::NotRunning
        );
        assert_eq!(
            classify("\tpid = 0\n", BootStatus::Http(200)),
            DaemonState::NotRunning
        );
        assert_eq!(
            classify("state = running\n", BootStatus::Http(200)),
            DaemonState::NotRunning
        );
        let list_only = "PID\tStatus\tLabel\n4321\t0\tdev.k2.daemon\n";
        assert_eq!(
            classify(list_only, BootStatus::Http(200)),
            DaemonState::NotRunning,
            "launchctl list success is not Running"
        );
        assert_eq!(status_label(DaemonState::NotRunning), "Daemon: Not running");
    }

    #[test]
    fn print_argv_is_not_list() {
        let argv = launchctl_print_argv(501);
        assert_eq!(
            argv,
            vec!["print".to_string(), format!("gui/501/{}.daemon", prefix())]
        );
        assert!(!argv.iter().any(|a| a == "list"));
    }

    #[test]
    fn boot_status_request_has_no_token_and_is_not_status() {
        let req = boot_status_request(8787);
        assert!(req.starts_with("GET /boot-status HTTP/1.1\r\n"), "{req}");
        assert!(!req.to_ascii_lowercase().contains("token"));
        assert!(!req.contains('?'));
        assert!(!req.to_ascii_lowercase().contains("authorization"));
    }

    #[test]
    fn http_status_parses_any_2xx_line() {
        assert_eq!(http_status_code(b"HTTP/1.1 200 OK\r\n"), Some(200));
        assert_eq!(http_status_code(b"HTTP/1.0 204 \r\n"), Some(204));
        assert_eq!(http_status_code(b"HTTP/1.1 403 Forbidden\r\n"), Some(403));
        assert_eq!(http_status_code(b"not http"), None);
        assert!(BootStatus::Http(200).is_2xx());
        assert!(!BootStatus::Http(403).is_2xx());
        assert!(!BootStatus::Http(199).is_2xx());
        assert!(!BootStatus::Http(300).is_2xx());
    }

    #[test]
    fn port_file_ignores_zero_and_blank() {
        assert_eq!(read_daemon_port("8787\n"), Some(8787));
        assert_eq!(read_daemon_port("  9 "), Some(9));
        assert_eq!(read_daemon_port("0"), None);
        assert_eq!(read_daemon_port(""), None);
        assert_eq!(read_daemon_port("nope"), None);
    }

    #[test]
    fn quit_unloads_daemon_plist_and_exits() {
        let home = Path::new("/Users/example");
        let plist = daemon_plist_path_under(home);
        assert_eq!(
            plist,
            PathBuf::from(format!("/Users/example/Library/LaunchAgents/{}.daemon.plist", prefix()))
        );
        assert!(!plist.ends_with(format!("{}.menubar.plist", prefix())));
        assert_eq!(
            unload_launchctl_args(&plist),
            vec![
                "unload".to_string(),
                "-w".to_string(),
                plist.display().to_string(),
            ]
        );
        assert_eq!(QUIT_LABEL, "Quit daemon");
    }

    #[test]
    fn helper_unload_targets_its_own_plist_with_w() {
        let home = Path::new("/Users/example");
        let plist = helper_plist_path_under(home);
        assert_eq!(
            plist,
            PathBuf::from(format!("/Users/example/Library/LaunchAgents/{}.menubar.plist", prefix()))
        );
        assert_eq!(HELPER_LABEL, format!("{}.menubar", prefix()));
        assert_ne!(HELPER_LABEL, DAEMON_LABEL);
        assert_ne!(plist, daemon_plist_path_under(home));
        // `-w` keeps login from starting the icon again; without the
        // unload, KeepAlive relaunches the helper as soon as it exits.
        assert_eq!(
            unload_launchctl_args(&plist),
            vec![
                "unload".to_string(),
                "-w".to_string(),
                format!("/Users/example/Library/LaunchAgents/{}.menubar.plist", prefix()),
            ]
        );
    }

    #[test]
    fn unload_already_stopped_is_success_other_errors_fail() {
        assert!(unload_succeeded(true, ""));
        assert!(unload_succeeded(false, "Unload failed: Could not find specified service\n"));
        assert!(unload_succeeded(false, "No such file or directory"));
        assert!(!unload_succeeded(false, "Load failed: 5: Input/output error"));
    }

    #[test]
    fn poll_interval_does_not_hammer() {
        assert!(POLL_INTERVAL >= Duration::from_secs(5));
    }

    #[test]
    fn missing_plist_quit_does_not_spawn_launchctl() {
        let missing =
            std::env::temp_dir().join(format!("k2-menubar-missing-{}.plist", std::process::id()));
        let _ = std::fs::remove_file(&missing);
        assert!(!missing.exists());
        #[cfg(unix)]
        {
            quit_daemon_plist(&missing).expect("missing plist is success");
            quit_helper_plist(&missing).expect("missing helper plist is success");
        }
        assert!(!missing.exists());
    }
}
