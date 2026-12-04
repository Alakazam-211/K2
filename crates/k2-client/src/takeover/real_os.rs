//! The takeover's [`Os`] on a Mac and a Linux desktop: plain syscalls,
//! `launchctl` in the person's GUI domain (macOS) or `systemctl --user`
//! (Linux), libproc for processes, and `/usr/bin/trash` (or Finder) for
//! the Trash. No keychain, no root, no prompts of its own except the
//! Finder fallback's Automation prompt (rig P9).

use std::cell::RefCell;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::os::{Job, Kind, Os, OtherUser};
use crate::k5_bridge::lock_handoff;

/// The engine's one-run-at-a-time lock, in K5's journal folder.
pub const RUN_LOCK_FILE: &str = "engine.lock";

pub struct RealOs {
    uid: u32,
    /// The engine's copy of K2's `daemon.lock` (`stop-old` to
    /// `release-home`).
    lock: RefCell<Option<File>>,
    /// The takeover socket while K5's daemon starts.
    gate: RefCell<Option<lock_handoff::Listener>>,
}

impl RealOs {
    pub fn new() -> RealOs {
        RealOs { uid: unsafe { libc::getuid() }, lock: RefCell::new(None), gate: RefCell::new(None) }
    }

    fn tool(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let out = crate::bg_proc::command(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "{program} {} exited {}: {}",
                args.join(" "),
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    #[cfg(target_os = "macos")]
    fn domain(&self) -> String {
        format!("gui/{}", self.uid)
    }

    #[cfg(target_os = "macos")]
    fn launchctl(&self, args: &[&str]) -> Result<(), String> {
        self.tool("/bin/launchctl", args).map(|_| ())
    }

    #[cfg(not(target_os = "macos"))]
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        let bin = ["/usr/bin/systemctl", "/bin/systemctl"].into_iter().find(|p| Path::new(p).exists()).ok_or("no systemctl")?;
        let mut all = vec!["--user"];
        all.extend_from_slice(args);
        self.tool(bin, &all)
    }

    /// A value from an XML `Info.plist` (`<key>K</key><string>V</string>`).
    #[cfg(target_os = "macos")]
    fn plist_string(app: &Path, key: &str) -> Option<String> {
        let plist = std::fs::read_to_string(app.join("Contents").join("Info.plist")).ok()?;
        let after = plist.split(&format!("<key>{key}</key>")).nth(1)?;
        let start = after.find("<string>")? + "<string>".len();
        let end = after[start..].find("</string>")? + start;
        let v = after[start..end].trim();
        (!v.is_empty()).then(|| v.to_string())
    }

    /// The bundle's main executable (`CFBundleExecutable` in Info.plist).
    #[cfg(target_os = "macos")]
    fn main_executable(app: &Path) -> Option<PathBuf> {
        let name = Self::plist_string(app, "CFBundleExecutable")?;
        (!name.contains('/')).then(|| app.join("Contents").join("MacOS").join(name))
    }

    #[cfg(target_os = "macos")]
    fn pid_path(pid: i32) -> Option<PathBuf> {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n <= 0 {
            return None;
        }
        buf.truncate(n as usize);
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf)))
    }

    fn boot_status(home: &Path) -> Option<serde_json::Value> {
        let raw = std::fs::read_to_string(home.join("daemon.port")).ok()?;
        let port = raw.trim().parse::<u16>().ok()?;
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(800)).ok()?;
        let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
        let _ = s.set_write_timeout(Some(Duration::from_millis(800)));
        s.write_all(b"GET /boot-status HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
        let mut body = Vec::new();
        let _ = s.take(64 * 1024).read_to_end(&mut body);
        let text = String::from_utf8_lossy(&body);
        let ok_status = text.lines().next().is_some_and(|l| l.split_whitespace().nth(1).is_some_and(|c| c.starts_with('2')));
        let json = text.split("\r\n\r\n").nth(1)?;
        if !ok_status {
            return None;
        }
        serde_json::from_str(json.trim()).ok()
    }

    /// This process's open files, by path (resolved by the kernel).
    #[cfg(target_os = "macos")]
    fn open_paths() -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir("/dev/fd").map_err(|e| format!("/dev/fd: {e}"))? {
            let Ok(e) = e else { continue };
            let Some(fd) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
            let mut buf = vec![0u8; libc::PATH_MAX as usize];
            // SAFETY: F_GETPATH writes at most PATH_MAX bytes into buf.
            if unsafe { libc::fcntl(fd, libc::F_GETPATH, buf.as_mut_ptr()) } == 0 {
                let n = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
                out.push(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..n])));
            }
        }
        Ok(out)
    }

    #[cfg(not(target_os = "macos"))]
    fn open_paths() -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir("/proc/self/fd").map_err(|e| format!("/proc/self/fd: {e}"))? {
            let Ok(e) = e else { continue };
            if let Ok(t) = std::fs::read_link(e.path()) {
                if t.is_absolute() {
                    out.push(t);
                }
            }
        }
        Ok(out)
    }

    /// The peer rule on the takeover socket: K5's daemon.
    #[cfg(target_os = "macos")]
    fn daemon_rule(&self, daemon: &Path) -> impl Fn(&std::os::unix::net::UnixStream) -> Result<(), crate::k5_bridge::peer::Refusal> {
        use crate::k5_bridge::peer::{check, Identity, PeerInspector, Refusal};
        let uid = self.uid;
        let want = daemon.to_path_buf();
        move |stream: &std::os::unix::net::UnixStream| {
            let inspector = crate::k5_bridge::mac::code::MacInspector;
            let mut peer = inspector.capture(stream).map_err(|e| Refusal { code: "peer-check:capture", detail: e })?;
            let who = Identity::K5Daemon;
            let facts = peer.facts(&who).map_err(|e| Refusal { code: "peer-check:read", detail: e })?;
            check(&who, &facts, uid)?;
            // The Steward's NIT: the very program the plan started, not any
            // signed K5 daemon of 0.47.0 or later.
            same_program(facts.executable.as_deref(), &want)?;
            peer.recheck(&who).map_err(|e| Refusal { code: "peer-check:recheck", detail: e })
        }
    }

    /// Linux: no code signature. The same user, running the very program
    /// the plan started (no new exposure: the bar of PRD 15).
    #[cfg(target_os = "linux")]
    fn daemon_rule(&self, daemon: &Path) -> impl Fn(&std::os::unix::net::UnixStream) -> Result<(), crate::k5_bridge::peer::Refusal> {
        use crate::k5_bridge::peer::Refusal;
        let uid = self.uid;
        let want = std::fs::canonicalize(daemon).unwrap_or_else(|_| daemon.to_path_buf());
        move |stream: &std::os::unix::net::UnixStream| {
            let (peer_uid, exe) = lock_handoff::linux_peer(stream).map_err(|e| Refusal { code: "peer-check:capture", detail: e })?;
            if peer_uid != uid {
                return Err(Refusal { code: "peer-check:uid", detail: format!("uid {peer_uid}, not {uid}") });
            }
            if exe != want {
                return Err(Refusal { code: "peer-check:path", detail: format!("{} is not {}", exe.display(), want.display()) });
            }
            Ok(())
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn daemon_rule(&self, _daemon: &Path) -> impl Fn(&std::os::unix::net::UnixStream) -> Result<(), crate::k5_bridge::peer::Refusal> {
        |_: &std::os::unix::net::UnixStream| Err(crate::k5_bridge::peer::Refusal { code: "peer-check:system", detail: "no peer check on this system".into() })
    }
}

/// The peer's main executable is the program the plan started (both
/// canonical; a peer whose path can't be read is refused).
pub fn same_program(executable: Option<&Path>, want: &Path) -> Result<(), crate::k5_bridge::peer::Refusal> {
    use crate::k5_bridge::peer::Refusal;
    let want = std::fs::canonicalize(want).map_err(|e| Refusal { code: "peer-check:path", detail: format!("{}: {e}", want.display()) })?;
    let Some(exe) = executable else { return Err(Refusal { code: "peer-check:path", detail: "the peer's program can't be read".into() }) };
    let got = std::fs::canonicalize(exe).map_err(|e| Refusal { code: "peer-check:path", detail: format!("{}: {e}", exe.display()) })?;
    if got != want {
        return Err(Refusal { code: "peer-check:path", detail: format!("{} is not {}", got.display(), want.display()) });
    }
    Ok(())
}

/// The engine's run lock: `flock` on `engine.lock` (0600, never a link) in
/// K5's journal folder, held until the returned value drops.
pub fn run_lock_in(dir: &Path) -> Result<Box<dyn std::any::Any>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let path = dir.join(RUN_LOCK_FILE);
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // SAFETY: the fd is open for the life of `f`.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = std::io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            "another takeover run is in progress (its lock is held); nothing was changed".to_string()
        } else {
            format!("{}: {e}", path.display())
        });
    }
    // The lock goes with the file: closed on drop, or with the process.
    Ok(Box::new(f))
}

impl Default for RealOs {
    fn default() -> Self {
        Self::new()
    }
}

impl Os for RealOs {
    fn kind(&self, path: &Path) -> Kind {
        match std::fs::symlink_metadata(path) {
            Err(_) => Kind::Missing,
            Ok(m) if m.file_type().is_symlink() => std::fs::read_link(path).map(Kind::Link).unwrap_or(Kind::Missing),
            Ok(m) if m.is_dir() => Kind::Dir,
            Ok(_) => Kind::File,
        }
    }

    fn kind_checked(&self, path: &Path) -> Result<Kind, String> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kind::Missing),
            Err(e) => Err(format!("can't look at {}: {e}", path.display())),
            Ok(m) if m.file_type().is_symlink() => std::fs::read_link(path).map(Kind::Link).map_err(|e| format!("can't read the link {}: {e}", path.display())),
            Ok(m) if m.is_dir() => Ok(Kind::Dir),
            Ok(_) => Ok(Kind::File),
        }
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, String> {
        std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
        let dir = path.parent().ok_or("no folder")?;
        let name = path.file_name().ok_or("no name")?.to_string_lossy();
        let tmp = dir.join(format!(".{name}.tmp.{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
            .map_err(|e| format!("open {}: {e}", tmp.display()))?;
        let done = f.write_all(bytes).and_then(|()| f.sync_all());
        drop(f);
        if let Err(e) = done {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("write {}: {e}", tmp.display()));
        }
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename onto {}: {e}", path.display())
        })?;
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), String> {
        std::fs::create_dir_all(path).map_err(|e| format!("create {}: {e}", path.display()))
    }

    fn ensure_private_dir(&self, dir: &Path) -> Result<(), String> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if std::fs::symlink_metadata(dir).is_err() {
            if let Some(parent) = dir.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
            use std::os::unix::fs::DirBuilderExt;
            if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(dir) {
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(format!("create {}: {e}", dir.display()));
                }
            }
        }
        let m = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{} is not a real folder", dir.display()));
        }
        if m.uid() != self.uid {
            return Err(format!("{} belongs to uid {}", dir.display(), m.uid()));
        }
        if m.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("chmod {}: {e}", dir.display()))?;
        }
        lock_handoff::socket_dir_ok(dir, self.uid)
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), String> {
        std::fs::rename(from, to).map_err(|e| format!("rename {} -> {}: {e}", from.display(), to.display()))
    }

    fn symlink(&self, target: &Path, link: &Path) -> Result<(), String> {
        std::os::unix::fs::symlink(target, link).map_err(|e| format!("link {}: {e}", link.display()))
    }

    fn remove_file(&self, path: &Path) -> Result<(), String> {
        std::fs::remove_file(path).map_err(|e| format!("remove {}: {e}", path.display()))
    }

    fn is_unused_leftover(&self, dir: &Path) -> bool {
        crate::home_move::is_unused_leftover(dir)
    }

    fn dir_writable(&self, dir: &Path) -> bool {
        let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }

    #[cfg(target_os = "macos")]
    fn job_loaded(&self, label: &str) -> bool {
        self.launchctl(&["print", &format!("{}/{label}", self.domain())]).is_ok()
    }

    #[cfg(not(target_os = "macos"))]
    fn job_loaded(&self, label: &str) -> bool {
        self.systemctl(&["is-active", "--quiet", label]).is_ok()
    }

    #[cfg(target_os = "macos")]
    fn job_stop(&self, job: &Job) -> Result<(), String> {
        // bootout = SIGTERM with no stop intent: the daemon keeps its
        // agents in k2-ptyd for the next daemon (daemon_stop rule 5).
        match self.launchctl(&["bootout", &format!("{}/{}", self.domain(), job.label)]) {
            Ok(()) => Ok(()),
            Err(_) if !self.job_loaded(&job.label) => Ok(()),
            Err(e) => Err(e),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn job_stop(&self, job: &Job) -> Result<(), String> {
        self.systemctl(&["stop", &job.label]).map(|_| ())
    }

    #[cfg(target_os = "macos")]
    fn job_start(&self, job: &Job) -> Result<(), String> {
        let file = job.file.to_string_lossy();
        // A disabled label (an earlier `launchctl disable`) refuses to load.
        let _ = self.launchctl(&["enable", &format!("{}/{}", self.domain(), job.label)]);
        match self.launchctl(&["bootstrap", &self.domain(), &file]) {
            Ok(()) => Ok(()),
            // Already loaded (exit 5, "Bootstrap failed: 5"): that is the goal.
            Err(_) if self.job_loaded(&job.label) => Ok(()),
            Err(e) => Err(e),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn job_start(&self, job: &Job) -> Result<(), String> {
        self.systemctl(&["daemon-reload"])?;
        self.systemctl(&["start", &job.label]).map(|_| ())
    }

    fn daemon_ready(&self, home: &Path) -> bool {
        Self::boot_status(home).is_some_and(|v| v.get("phase").and_then(|p| p.as_str()) == Some("ready"))
    }

    fn daemon_version(&self, home: &Path) -> Option<String> {
        Self::boot_status(home).and_then(|v| v.get("version").and_then(|p| p.as_str()).map(str::to_string))
    }

    #[cfg(target_os = "macos")]
    fn app_version(&self, app: &Path) -> Option<String> {
        Self::plist_string(app, "CFBundleShortVersionString")
    }

    #[cfg(not(target_os = "macos"))]
    fn app_version(&self, _app: &Path) -> Option<String> {
        None
    }

    fn lock_held(&self, home: &Path) -> bool {
        let Ok(f) = std::fs::File::open(home.join("daemon.lock")) else { return false };
        let fd = f.as_raw_fd();
        if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            unsafe { libc::flock(fd, libc::LOCK_UN) };
            return false;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)
    }

    fn take_lock(&self, home: &Path, secs: u64) -> Result<bool, String> {
        if self.lock.borrow().is_some() {
            return Ok(true);
        }
        match lock_handoff::open_lock_within(&home.join("daemon.lock"), Duration::from_secs(secs)) {
            Ok(Some(f)) => {
                *self.lock.borrow_mut() = Some(f);
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }

    fn release_lock(&self) {
        drop(self.lock.borrow_mut().take());
    }

    fn open_handles_under(&self, dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        let mut roots: Vec<PathBuf> = Vec::new();
        for d in dirs {
            roots.push(d.clone());
            if let Ok(c) = std::fs::canonicalize(d) {
                roots.push(c);
            }
        }
        Ok(Self::open_paths()?.into_iter().filter(|p| roots.iter().any(|r| p.starts_with(r))).collect())
    }

    #[cfg(not(target_os = "macos"))]
    fn app_pids(&self, _app: &Path) -> Vec<i32> {
        // An app bundle is a Mac's; a Linux desktop's K2 AppImage quits
        // with its daemon's unit.
        Vec::new()
    }

    #[cfg(target_os = "macos")]
    fn app_pids(&self, app: &Path) -> Vec<i32> {
        // The app's main executable only: the daemon helper and the
        // sidecars in Contents/MacOS are launchd's (stop-old) or the
        // daemon's, never signalled by hand.
        let Some(exe) = Self::main_executable(app) else { return Vec::new() };
        let Some(pids) = crate::mac_proc::all_pids() else { return Vec::new() };
        pids.into_iter()
            .filter(|p| *p > 0 && *p != std::process::id() as i32)
            .filter(|p| crate::mac_proc::bsd_info(*p).is_some_and(|i| i.uid == self.uid))
            .filter(|p| Self::pid_path(*p).as_deref() == Some(exe.as_path()))
            .collect()
    }

    fn terminate(&self, pid: i32) -> Result<(), String> {
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
    }

    fn pid_alive(&self, pid: i32) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    fn open_app(&self, app: &Path) -> Result<(), String> {
        let st = crate::bg_proc::command("/usr/bin/open").arg(app).status().map_err(|e| format!("open: {e}"))?;
        if st.success() { Ok(()) } else { Err(format!("open {} exited {:?}", app.display(), st.code())) }
    }

    fn trash(&self, path: &Path) -> Result<(), String> {
        // macOS 15+ ships /usr/bin/trash (NSFileManager, no Automation
        // prompt); older systems ask Finder. Linux: gio.
        let out = if Path::new("/usr/bin/trash").exists() {
            crate::bg_proc::command("/usr/bin/trash").arg(path).output()
        } else if cfg!(not(target_os = "macos")) {
            crate::bg_proc::command("gio").arg("trash").arg(path).output()
        } else {
            let p = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
            crate::bg_proc::command("/usr/bin/osascript")
                .args(["-e", &format!("tell application \"Finder\" to delete POSIX file \"{p}\"")])
                .output()
        }
        .map_err(|e| format!("trash: {e}"))?;
        if out.status.success() && !path.exists() {
            Ok(())
        } else {
            Err(format!("can't move {} to the Trash: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    fn run(&self, program: &Path, args: &[&str]) -> Result<(), String> {
        let program = program.to_str().ok_or("the program's path is not UTF-8")?;
        self.tool(program, args).map(|_| ())
    }

    fn gate_open(&self, dir: &Path) -> Result<(), String> {
        let l = lock_handoff::Listener::bind(dir, self.uid)?;
        *self.gate.borrow_mut() = Some(l);
        Ok(())
    }

    fn gate_await(&self, daemon: &Path, secs: u64) -> Result<Vec<String>, String> {
        let gate = self.gate.borrow();
        let l = gate.as_ref().ok_or("the takeover socket isn't open")?;
        let rule = self.daemon_rule(daemon);
        let mut refused = Vec::new();
        l.await_daemon(&rule, Duration::from_secs(secs), &mut refused).map_err(|e| {
            if refused.is_empty() { e } else { format!("{e}; refused: {}", refused.join("; ")) }
        })?;
        Ok(refused)
    }

    fn gate_close(&self) {
        drop(self.gate.borrow_mut().take());
    }

    fn veto_commit(&self, dir: &Path) -> Result<(), String> {
        super::commit_gate::veto(dir).map_err(|e| format!("the undo's veto in {}: {e}", dir.display()))
    }

    fn clear_veto(&self, dir: &Path) -> Result<(), String> {
        super::commit_gate::clear(dir).map_err(|e| format!("clear the undo's veto in {}: {e}", dir.display()))
    }

    fn run_lock(&self, dir: &Path) -> Result<Box<dyn std::any::Any>, String> {
        run_lock_in(dir)
    }

    #[cfg(target_os = "macos")]
    fn other_users_with_k2(&self) -> Result<Vec<OtherUser>, String> {
        let own = crate::k5_bridge::real_home::real_user_home().ok_or("no user record for this account")?;
        let text = self.tool("/usr/bin/dscl", &[".", "-list", "/Users", "NFSHomeDirectory"])?;
        Ok(super::os::guard_from_homes(&own, &super::os::parse_dscl_homes(&text), &super::os::home_uses_k2))
    }

    #[cfg(not(target_os = "macos"))]
    fn other_users_with_k2(&self) -> Result<Vec<OtherUser>, String> {
        let own = crate::k5_bridge::real_home::real_user_home().ok_or("no user record for this account")?;
        let text = std::fs::read_to_string("/etc/passwd").map_err(|e| format!("/etc/passwd: {e}"))?;
        Ok(super::os::guard_from_homes(&own, &super::os::parse_passwd_homes(&text), &super::os::home_uses_k2))
    }

    fn now_secs(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }

    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}
