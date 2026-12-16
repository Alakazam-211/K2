//! Exec self-upgrade, Unix.
//!
//! On `upgrade{exe}` ptyd:
//! 1. runs `exe --selftest --state-format 1` (10 s bound; it must exit 0
//!    and print `ok <version> 1`) and refuses a downgrade;
//! 2. takes any input already queued on attached data streams, then
//!    serializes its full state — every session with its master fd, child
//!    pid, state, ring at exact offsets and pending input, exited-unacked
//!    records, held fds by name, the boot id and the key — to a memfd
//!    (Linux) or an unlinked 0600 file in `<home>/run/ptyd/` (macOS, or
//!    a Linux kernel without memfd);
//! 3. answers `ok`, closes every client connection, and clears
//!    `FD_CLOEXEC` on the masters, the held fds, the `ctl.sock` listener,
//!    the lock file and the state fd;
//! 4. `execve(exe, [<program>,"--resume-state-fd",N,"--listen-fd",M])`
//!    with its own allowlisted environment ([`Names::env_allowed`]).
//!
//! The pid, the fds and the parent/child links are kept, so `waitpid`
//! still works; the new image ([`resume`]) sets CLOEXEC back on everything
//! it inherited, re-hardens itself (exec resets dumpability) and reaps any
//! child that exited during the gap. The boot id and the key are the same,
//! so the owner reconnects (the listener never closed) to "the same ptyd".
//!
//! A failure before `ok` answers `upgrade_failed` and changes nothing. An
//! `execve` failure after `ok` restores CLOEXEC and keeps serving the old
//! image: clients reconnect and see the old version.

use std::ffi::CString;
use std::io::{BufReader, BufWriter, Read, Seek};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use super::*;
use crate::proto::parse_version;

/// The state layout this build writes and reads.
pub const STATE_FORMAT: u32 = 1;
const SELFTEST_TIMEOUT: Duration = Duration::from_secs(10);
const OK_FLUSH: Duration = Duration::from_secs(2);
/// Header JSON cap (metas are ≤ 64 KiB each).
const MAX_HEADER: u64 = 256 << 20;

/// `<program> --selftest --state-format N`: the line a healthy new image
/// prints, or why it can't take over.
pub fn selftest_reply(names: &Names, format: Option<&str>) -> Result<String, String> {
    match format.map(|f| f.parse::<u32>()) {
        Some(Ok(STATE_FORMAT)) => Ok(format!("ok {} {}", PTYD_VERSION, STATE_FORMAT)),
        Some(Ok(f)) => Err(format!("state format {f} is not supported (this build reads {STATE_FORMAT})")),
        _ => Err(format!("usage: {} --selftest --state-format N", names.program)),
    }
}

#[derive(Serialize, Deserialize)]
struct State {
    format: u32,
    from_version: String,
    boot_id: String,
    /// hex; the key file is left as it is.
    key: String,
    lock_fd: i32,
    sessions: Vec<SessionRec>,
    held: Vec<HeldRec>,
    /// The running host's budgets, kept by the new image. Absent in the
    /// state of a host without them: the new image uses its own
    /// configuration. A host without them ignores the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limits: Option<Limits>,
    /// The owner epoch, so data streams of the owner before the upgrade
    /// stay older than the next one. Absent in an older image's state: 0.
    #[serde(default)]
    owner_epoch: u64,
}

#[derive(Serialize, Deserialize)]
struct SessionRec {
    sid: String,
    pid: i32,
    master_fd: Option<i32>,
    ring_cap: usize,
    ring_start: u64,
    ring_len: usize,
    input_len: usize,
    exited: Option<ExitRec>,
    cols: u16,
    rows: u16,
    started_at: u64,
    meta: serde_json::Value,
    /// `spawn{hold_pty}` (0.3.0). Absent in an older image's state: no hold.
    #[serde(default)]
    hold_pty: bool,
}

#[derive(Serialize, Deserialize)]
struct ExitRec {
    code: Option<i32>,
    signal: Option<i32>,
    at: u64,
    /// How long ago it exited (the TTL clock).
    age_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct HeldRec {
    name: String,
    fd: i32,
    unlink: Option<String>,
}

struct Prepared {
    // Linux execs the verified fd (fexecve); only macOS execs by path.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    exe: CString,
    argv: Vec<CString>,
    envp: Vec<CString>,
    state: OwnedFd,
    to_version: String,
    verified: Verified,
}

/// The upgrade candidate, opened once and checked.
struct Verified {
    fd: OwnedFd,
    dev: u64,
    ino: u64,
    sha256: String,
}

/// Largest exe ptyd will hash (a host binary is ~1–2 MiB).
const MAX_EXE: u64 = 256 << 20;

impl Verified {
    /// What the selftest runs: on Linux the opened file itself (the child
    /// gets it at [`SELFTEST_FD`] and execs `/proc/self/fd/<that>`; ptyd is
    /// non-dumpable, so `/proc/<ptyd>/fd` isn't reachable from a child);
    /// on macOS the path, re-checked to still be the same file.
    fn selftest_target(&self, path: &Path) -> Result<(PathBuf, Option<RawFd>), String> {
        if cfg!(target_os = "linux") {
            Ok((PathBuf::from(format!("/proc/self/fd/{SELFTEST_FD}")), Some(self.fd.as_raw_fd())))
        } else {
            self.path_still_matches(path)?;
            Ok((path.to_path_buf(), None))
        }
    }

    /// The path still names the opened file (same device + inode, not a
    /// symlink) and still hashes to the expected value.
    fn path_still_matches(&self, path: &Path) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let md = std::fs::symlink_metadata(path).map_err(|e| format!("lstat: {}", e.kind()))?;
        if md.file_type().is_symlink() || md.dev() != self.dev || md.ino() != self.ino {
            return Err("the exe path no longer names the verified file".into());
        }
        let again = open_verified(path, &self.sha256)?;
        if again.dev != self.dev || again.ino != self.ino {
            return Err("the exe path no longer names the verified file".into());
        }
        Ok(())
    }
}

/// Open `path` with O_NOFOLLOW and check the opened file: regular, owned
/// by our euid, not group/other-writable, sha256 == `want` (hex).
fn open_verified(path: &Path, want: &str) -> Result<Verified, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path).map_err(|e| format!("open: {}", e.kind()))?;
    let md = f.metadata().map_err(|e| format!("fstat: {}", e.kind()))?;
    if !md.is_file() {
        return Err("not a regular file".into());
    }
    if md.uid() != crate::sys::euid() {
        return Err(format!("owned by uid {}, not ours", md.uid()));
    }
    if md.mode() & 0o022 != 0 {
        return Err(format!("mode {:o} is group/other-writable", md.mode() & 0o777));
    }
    if md.len() > MAX_EXE {
        return Err("too large".into());
    }
    let mut bytes = Vec::with_capacity(md.len() as usize);
    (&f).take(MAX_EXE).read_to_end(&mut bytes).map_err(|e| format!("read: {}", e.kind()))?;
    let got = crate::auth::sha256_hex(&bytes);
    if !got.eq_ignore_ascii_case(want.trim()) {
        return Err(format!("sha256 mismatch (got {}…)", &got[..12]));
    }
    Ok(Verified { fd: OwnedFd::from(f), dev: md.dev(), ino: md.ino(), sha256: want.trim().to_ascii_lowercase() })
}

impl Server {
    pub(super) fn do_upgrade(&mut self, id: u64, rid: Option<u64>, exe: String, sha256: Option<String>) {
        let fail = |s: &mut Server, why: String| {
            s.log.line(&format!("upgrade_failed: {why}"));
            s.reply(id, rid, err("upgrade_failed", &why));
        };
        let path = Path::new(&exe);
        if !path.is_absolute() {
            return fail(self, "exe must be an absolute path".into());
        }
        if self.shutting_down.is_some() {
            return fail(self, "busy: shutting down".into());
        }
        if self.sessions.values().any(|s| s.kill_deadline.is_some()) {
            return fail(self, "busy: a kill is in progress".into());
        }
        // Open the candidate ONCE and check what was
        // opened (ours, not group/other-writable, the expected sha256);
        // the selftest and the exec then use that very file.
        let Some(want) = sha256.filter(|h| !h.is_empty()) else {
            return fail(self, "sha256 required".into());
        };
        let verified = match open_verified(path, &want) {
            Ok(v) => v,
            Err(e) => return fail(self, format!("exe: {e}")),
        };
        let (target, target_fd) = match verified.selftest_target(path) {
            Ok(t) => t,
            Err(e) => return fail(self, format!("exe: {e}")),
        };
        let to_version = match selftest(&self.cfg.paths.names, &target, target_fd, SELFTEST_TIMEOUT) {
            Ok(v) => v,
            Err(e) => return fail(self, format!("selftest: {e}")),
        };
        match (parse_version(&to_version), parse_version(PTYD_VERSION)) {
            (Some(new), Some(cur)) if new < cur => return fail(self, format!("downgrade {PTYD_VERSION} -> {to_version} refused")),
            (Some(_), Some(_)) => {}
            _ => return fail(self, format!("unparsable version {to_version:?}")),
        }
        // Input the owner already wrote to a data stream is part of the
        // state, within the budget; input that can't be taken yet would
        // die with the socket, so the upgrade waits for it.
        if self.input_pending_for_upgrade() {
            return fail(self, "busy: input pending (a child isn't reading its input)".into());
        }
        // The new image must be able to read the state back, or every
        // session is lost after the exec: check before answering.
        if let Err(e) = self.state_resumable() {
            return fail(self, format!("state: {e}"));
        }
        let prep = match self.prepare_exec(&exe, to_version, verified) {
            Ok(p) => p,
            Err(e) => return fail(self, e),
        };
        self.log.line(&format!("upgrade: v{} -> v{} sessions={} held={}", PTYD_VERSION, prep.to_version, self.sessions.len(), self.held.len()));
        self.reply(id, rid, Reply::Ok);
        self.flush_blocking(id, OK_FLUSH);
        let ids: Vec<u64> = self.conns.keys().copied().collect();
        for c in ids {
            self.drop_conn(c);
        }
        let inherit = self.inherited_fds(prep.state.as_raw_fd());
        for fd in &inherit {
            let _ = set_cloexec(*fd, false);
        }
        let e = exec(&prep, &self.cfg.paths.names);
        // Still here: the exec failed. Keep serving the old image.
        for fd in &inherit {
            let _ = set_cloexec(*fd, true);
        }
        drop(prep);
        self.log.line(&format!("upgrade_failed: exec: {}; still serving v{}", e.kind(), PTYD_VERSION));
    }

    fn prepare_exec(&mut self, exe: &str, to_version: String, verified: Verified) -> Result<Prepared, String> {
        use std::os::unix::ffi::OsStrExt;
        let state = self.write_state().map_err(|e| format!("state: {e}"))?;
        let c = |s: &str| CString::new(s).map_err(|_| "NUL byte in the exe path".to_string());
        let names = self.cfg.paths.names;
        let argv =
            vec![c(names.program)?, c("--resume-state-fd")?, c(&state.as_raw_fd().to_string())?, c("--listen-fd")?, c(&self.listener.as_raw_fd().to_string())?];
        // The new image gets the allowlist only (also drops test knobs).
        let envp = std::env::vars_os()
            .filter(|(k, _)| k.to_str().is_some_and(|k| names.env_allowed(k)))
            .filter_map(|(k, v)| {
                let mut b = k.as_bytes().to_vec();
                b.push(b'=');
                b.extend_from_slice(v.as_bytes());
                CString::new(b).ok()
            })
            .collect();
        Ok(Prepared { exe: c(exe)?, argv, envp, state, to_version, verified })
    }

    /// Every fd the new image takes over.
    fn inherited_fds(&self, state: RawFd) -> Vec<RawFd> {
        let mut v = vec![state, self.listener.as_raw_fd(), self._lock.as_raw_fd()];
        v.extend(self.sessions.values().filter_map(|s| s.master.as_ref().map(|m| m.as_raw_fd())));
        v.extend(self.held.values().map(|h| h.fd.as_raw_fd()));
        v
    }

    /// Write one connection's queued bytes, waiting up to `within`.
    fn flush_blocking(&mut self, id: u64, within: Duration) {
        let deadline = Instant::now() + within;
        loop {
            self.conn_writable(id);
            let Some(c) = self.conns.get(&id) else { return };
            if c.wbuf.is_empty() || c.closing {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            let mut p = libc::pollfd { fd: c.sock.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
            // SAFETY: one valid pollfd.
            unsafe { libc::poll(&mut p, 1, left.as_millis().clamp(1, 1000) as i32) };
        }
    }

    /// Whether a new image (with this build's reader) can read the state
    /// this host would hand over.
    fn state_resumable(&self) -> Result<(), String> {
        let sizes: Vec<(usize, usize, usize)> = self.sessions.values().map(|s| (s.ring.cap(), s.ring.len(), s.input.len())).collect();
        let header = serde_json::to_vec(&self.state_header().1).map_err(|e| e.to_string())?.len() as u64;
        state_fits(&sizes, header)
    }

    /// The state's header (sessions in id order) and that order.
    fn state_header(&self) -> (Vec<&String>, State) {
        let mut sids: Vec<&String> = self.sessions.keys().collect();
        sids.sort();
        let sessions = sids
            .iter()
            .map(|sid| {
                let s = &self.sessions[*sid];
                SessionRec {
                    sid: (*sid).clone(),
                    pid: s.pid,
                    master_fd: s.master.as_ref().map(|m| m.as_raw_fd()),
                    ring_cap: s.ring.cap(),
                    ring_start: s.ring.start(),
                    ring_len: s.ring.len(),
                    input_len: s.input.len(),
                    exited: match s.state {
                        SState::Running => None,
                        SState::Exited { code, signal, at, when } => Some(ExitRec { code, signal, at, age_ms: when.elapsed().as_millis() as u64 }),
                    },
                    cols: s.cols,
                    rows: s.rows,
                    started_at: s.started_at,
                    meta: s.meta.clone(),
                    hold_pty: s.hold_pty,
                }
            })
            .collect();
        let held = self
            .held
            .iter()
            .map(|(n, h)| HeldRec { name: n.clone(), fd: h.fd.as_raw_fd(), unlink: h.unlink.as_ref().map(|p| p.to_string_lossy().into_owned()) })
            .collect();
        let st = State {
            format: STATE_FORMAT,
            from_version: PTYD_VERSION.into(),
            boot_id: self.boot_id.clone(),
            key: auth::hex(&self.key),
            lock_fd: self._lock.as_raw_fd(),
            sessions,
            held,
            limits: Some(self.cfg.limits),
            owner_epoch: self.owner_epoch,
        };
        (sids, st)
    }

    fn write_state(&self) -> io::Result<OwnedFd> {
        let mut f = std::fs::File::from(state_file(&self.cfg.paths.dir, self.cfg.paths.names.program)?);
        let (sids, st) = self.state_header();
        let hdr = serde_json::to_vec(&st).map_err(io::Error::other)?;
        {
            let mut w = BufWriter::with_capacity(1 << 20, &mut f);
            w.write_all(&self.cfg.paths.names.state_magic)?;
            w.write_all(&(hdr.len() as u64).to_be_bytes())?;
            w.write_all(&hdr)?;
            for sid in &sids {
                let s = &self.sessions[*sid];
                let (a, b) = s.ring.slices_from(s.ring.start());
                w.write_all(a)?;
                w.write_all(b)?;
                let (a, b) = s.input.as_slices();
                w.write_all(a)?;
                w.write_all(b)?;
            }
            w.flush()?;
        }
        Ok(OwnedFd::from(f))
    }
}

/// A memfd (Linux), else an unlinked 0600 file in the 0700 ptyd dir.
/// CLOEXEC until the exec.
fn state_file(dir: &Path, program: &str) -> io::Result<OwnedFd> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let name = CString::new(format!("{program}-state")).map_err(io::Error::other)?;
        // SAFETY: memfd_create with a NUL-terminated name.
        let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if fd >= 0 {
            // SAFETY: fresh fd.
            return Ok(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        // ENOSYS (kernel < 3.17) or a seccomp filter: the file fallback.
    }
    // The file fallback (and macOS) has no name to show.
    let _ = program;
    use std::os::unix::fs::OpenOptionsExt;
    let name = dir.join(format!(".upgrade-state-{}-{}", std::process::id(), auth::hex(&auth::random_bytes::<6>()?)));
    let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&name)?;
    std::fs::remove_file(&name)?;
    Ok(OwnedFd::from(f))
}

fn exec(p: &Prepared, names: &Names) -> io::Error {
    // Test knob (debug builds only): exercise the exec-failure path.
    if cfg!(debug_assertions) && std::env::var_os(names.var("TEST_FAIL_EXEC")).is_some() {
        return io::Error::from_raw_os_error(libc::ENOEXEC);
    }
    let mut argv: Vec<*const libc::c_char> = p.argv.iter().map(|c| c.as_ptr()).collect();
    argv.push(std::ptr::null());
    let mut envp: Vec<*const libc::c_char> = p.envp.iter().map(|c| c.as_ptr()).collect();
    envp.push(std::ptr::null());
    // Exec the file that was verified, not whatever the
    // path names now. Linux: `fexecve` on the opened fd (an ELF image; the
    // fd's CLOEXEC is fine for that). macOS has no fexecve: the path must
    // still be the same, unchanged file right before `execve`.
    #[cfg(target_os = "linux")]
    {
        // SAFETY: NUL-terminated arrays of valid C strings that outlive the call.
        unsafe { libc::fexecve(p.verified.fd.as_raw_fd(), argv.as_ptr(), envp.as_ptr()) };
    }
    #[cfg(not(target_os = "linux"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(p.exe.as_bytes()));
        if let Err(e) = p.verified.path_still_matches(path) {
            return io::Error::new(io::ErrorKind::PermissionDenied, e);
        }
        // SAFETY: NUL-terminated arrays of valid C strings that outlive the call.
        unsafe { libc::execve(p.exe.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    }
    io::Error::last_os_error()
}

/// The fd the verified exe sits at in the selftest child (Linux).
const SELFTEST_FD: RawFd = 100;

/// Run `exe --selftest --state-format 1` with a bound. `Ok(version)`.
/// `fd`: the verified exe, put at [`SELFTEST_FD`] in the child (without
/// CLOEXEC, so a script's interpreter can open it too); `exe` is then
/// `/proc/self/fd/<SELFTEST_FD>`.
fn selftest(names: &Names, exe: &Path, fd: Option<RawFd>, within: Duration) -> Result<String, String> {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(exe);
    if let Some(src) = fd {
        // SAFETY: dup2 is async-signal-safe; runs in the forked child.
        unsafe {
            cmd.pre_exec(move || {
                if src == SELFTEST_FD {
                    // dup2 onto itself keeps CLOEXEC: clear it instead.
                    if libc::fcntl(src, libc::F_SETFD, 0) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                } else if libc::dup2(src, SELFTEST_FD) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = cmd
        .args(["--selftest", "--state-format", &STATE_FORMAT.to_string()])
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| names.env_allowed(k))))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("did not start: {}", e.kind()))?;
    let mut out = child.stdout.take().ok_or("no stdout")?;
    set_nonblocking(out.as_raw_fd(), true).map_err(|e| e.kind().to_string())?;
    let mut buf = Vec::new();
    let drain = |out: &mut std::process::ChildStdout, buf: &mut Vec<u8>| {
        let mut chunk = [0u8; 512];
        loop {
            match out.read(&mut chunk) {
                Ok(0) => return,
                Ok(n) if buf.len() < 4096 => buf.extend_from_slice(&chunk[..n]),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            }
        }
    };
    let deadline = Instant::now() + within;
    let status = loop {
        drain(&mut out, &mut buf);
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => return Err(format!("wait: {}", e.kind())),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out after {} s", within.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    drain(&mut out, &mut buf);
    if !status.success() {
        return Err(format!("exited {status}"));
    }
    let text = String::from_utf8_lossy(&buf);
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        ["ok", v, f] if *f == STATE_FORMAT.to_string() => Ok((*v).to_string()),
        _ => Err(format!("unexpected answer {:?}", text.chars().take(80).collect::<String>())),
    }
}

// ---------------------------------------------------------------- resume

/// Take ownership of an fd the previous image left open; CLOEXEC again
/// (nothing ptyd holds may reach a child).
fn take_inherited(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 3 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("inherited fd {fd} is a std fd")));
    }
    // SAFETY: probing an fd number.
    cvt(unsafe { libc::fcntl(fd, libc::F_GETFD) })?;
    set_cloexec(fd, true)?;
    // SAFETY: the previous image handed this fd to us; nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

type Payload = Vec<(Vec<u8>, Vec<u8>)>;

/// What [`read_state`] accepts: each session's ring within its cap and
/// [`crate::ring::MAX_RING`], its pending input within
/// [`super::input::MAX_INPUT_LIMIT`], and the header within its cap.
/// `sizes`: (ring cap, ring bytes, input bytes) per session.
fn state_fits(sizes: &[(usize, usize, usize)], header: u64) -> Result<(), String> {
    if header > MAX_HEADER {
        return Err(format!("a header of {header} bytes (at most {MAX_HEADER})"));
    }
    for (i, (cap, ring, input)) in sizes.iter().enumerate() {
        if ring > cap || *cap > crate::ring::MAX_RING {
            return Err(format!("session {i}: ring {ring} of {cap}"));
        }
        if *input > super::input::MAX_INPUT_LIMIT {
            return Err(format!("session {i}: {input} bytes of pending input (at most {})", super::input::MAX_INPUT_LIMIT));
        }
    }
    Ok(())
}

fn read_state(fd: OwnedFd, names: &Names) -> io::Result<(State, Payload)> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let mut f = std::fs::File::from(fd);
    f.seek(io::SeekFrom::Start(0))?;
    let mut r = BufReader::with_capacity(1 << 20, f);
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if magic != names.state_magic {
        return Err(bad(format!("not a {} state", names.program)));
    }
    let mut len = [0u8; 8];
    r.read_exact(&mut len)?;
    let len = u64::from_be_bytes(len);
    if len > MAX_HEADER {
        return Err(bad(format!("header of {len} bytes")));
    }
    let mut hdr = vec![0u8; len as usize];
    r.read_exact(&mut hdr)?;
    let st: State = serde_json::from_slice(&hdr).map_err(|e| bad(e.to_string()))?;
    if st.format != STATE_FORMAT {
        return Err(bad(format!("state format {} (this build reads {STATE_FORMAT})", st.format)));
    }
    let mut payload = Vec::with_capacity(st.sessions.len());
    for s in &st.sessions {
        if state_fits(&[(s.ring_cap, s.ring_len, s.input_len)], len).is_err() {
            return Err(bad(format!("session {} sizes", s.sid)));
        }
        let mut ring = vec![0u8; s.ring_len];
        r.read_exact(&mut ring)?;
        let mut input = vec![0u8; s.input_len];
        r.read_exact(&mut input)?;
        payload.push((ring, input));
    }
    Ok((st, payload))
}

/// `<program> --resume-state-fd N --listen-fd M`: the new image after an
/// upgrade exec. Same pid, same children, same boot id and key.
pub fn resume(cfg: Config, state_fd: RawFd, listen_fd: RawFd) -> io::Result<Exit> {
    let mut log = Log::open(&cfg.paths);
    match resume_server(cfg, state_fd, listen_fd) {
        Ok(mut s) => {
            // Children that exited while the image was being replaced.
            let running: Vec<String> = s.sessions.iter().filter(|(_, x)| x.running()).map(|(k, _)| k.clone()).collect();
            for sid in running {
                s.try_reap(&sid);
            }
            let r = s.run();
            s.cleanup();
            r.map(|()| Exit::Clean)
        }
        Err(e) => {
            log.line(&format!("resume failed: {e}"));
            Err(e)
        }
    }
}

fn resume_server(mut cfg: Config, state_fd: RawFd, listen_fd: RawFd) -> io::Result<Server> {
    let (st, payload) = read_state(take_inherited(state_fd)?, &cfg.paths.names)?;
    if let Some(limits) = st.limits {
        limits.validate().map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("limits: {e}")))?;
        cfg.limits = limits;
    }
    let listener = take_inherited(listen_fd)?;
    let lock = std::fs::File::from(take_inherited(st.lock_fd)?);
    let key: [u8; auth::KEY_LEN] = auth::unhex(&st.key).and_then(|k| k.try_into().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "key"))?;
    let mut sessions = HashMap::new();
    for (rec, (ring, input)) in st.sessions.into_iter().zip(payload) {
        let master = rec.master_fd.map(take_inherited).transpose()?;
        let state = match rec.exited {
            None => SState::Running,
            Some(e) => SState::Exited {
                code: e.code,
                signal: e.signal,
                at: e.at,
                when: Instant::now().checked_sub(Duration::from_millis(e.age_ms)).unwrap_or_else(Instant::now),
            },
        };
        let list_bound = record_bound(&rec.sid, &rec.meta);
        sessions.insert(
            rec.sid,
            Session {
                pid: rec.pid,
                master,
                ring: Ring::restore(rec.ring_cap, rec.ring_start, ring),
                state,
                cols: rec.cols,
                rows: rec.rows,
                started_at: rec.started_at,
                meta: rec.meta,
                input: VecDeque::from(input),
                stream: None,
                sent: 0,
                kill_deadline: None,
                kill_waiters: Vec::new(),
                hold_pty: rec.hold_pty,
                list_bound,
            },
        );
    }
    let mut held = HashMap::new();
    for h in st.held {
        held.insert(h.name, Held { fd: take_inherited(h.fd)?, unlink: h.unlink.map(PathBuf::from) });
    }
    let sig_r = install_signals()?;
    // exec reset dumpability: harden the new image again.
    harden_process();
    let mut log = Log::open(&cfg.paths);
    log.line(&format!("resumed v{} from v{} sessions={} held={}", PTYD_VERSION, st.from_version, sessions.len(), held.len()));
    let idle_since = sessions.is_empty().then(Instant::now);
    Ok(Server {
        cfg,
        log,
        key,
        boot_id: st.boot_id,
        listener,
        sig_r,
        conns: HashMap::new(),
        next_conn: 1,
        sessions,
        owner: None,
        owner_since: None,
        ownerless_since: Some(Instant::now()),
        idle_since,
        held,
        shutting_down: None,
        exit_now: false,
        orphan_warned: false,
        keep_holds: false,
        owner_epoch: st.owner_epoch,
        _lock: lock,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The writer checks the same bounds the reader enforces, at and past
    /// each boundary, so an upgrade is refused before the exec rather than
    /// failing after it.
    #[test]
    fn a_state_the_reader_would_refuse_is_refused_before_the_exec() {
        let max_in = super::super::input::MAX_INPUT_LIMIT;
        let ring = crate::ring::MAX_RING;
        assert!(state_fits(&[(ring, ring, max_in)], MAX_HEADER).is_ok());
        assert!(state_fits(&[(ring, ring, max_in + 1)], 10).is_err());
        assert!(state_fits(&[(ring + 1, 0, 0)], 10).is_err());
        assert!(state_fits(&[(100, 101, 0)], 10).is_err());
        assert!(state_fits(&[], MAX_HEADER + 1).is_err());
    }

    #[test]
    fn selftest_reply_accepts_only_this_format() {
        let n = Names::KESSEL;
        assert_eq!(selftest_reply(&n, Some("1")).unwrap(), format!("ok {PTYD_VERSION} 1"));
        assert!(selftest_reply(&n, Some("2")).is_err());
        assert!(selftest_reply(&n, Some("x")).is_err());
        assert!(selftest_reply(&n, None).is_err());
    }
}
