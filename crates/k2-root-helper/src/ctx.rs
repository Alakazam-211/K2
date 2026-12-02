//! Everything with a side effect goes through [`Ctx`] (§14): the root the
//! fixed paths resolve under, child processes ([`Exec`]), the process table
//! ([`Procs`], for the caller walk), randomness, and the audit sink.
//!
//! [`Ctx::production`] is the only constructor the binary uses: root `/`,
//! real owners, real processes. There is no env var or argv that changes
//! any of it. Tests build a `Ctx` over a temp dir with fakes.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use k2_root_proto::paths::{CHILD_PATH, HELPER_PATH};
use k2_root_proto::verbs::exit;

use crate::fsx::Dir;

/// A refusal or failure: exit code + one short line. Never caller bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub code: i32,
    pub msg: String,
}

impl Fail {
    pub fn argv(msg: impl Into<String>) -> Self {
        Self {
            code: exit::ARGV,
            msg: msg.into(),
        }
    }
    pub fn state(msg: impl Into<String>) -> Self {
        Self {
            code: exit::STATE,
            msg: msg.into(),
        }
    }
    pub fn sig(msg: impl Into<String>) -> Self {
        Self {
            code: exit::SIGNATURE,
            msg: msg.into(),
        }
    }
    pub fn io(msg: impl Into<String>) -> Self {
        Self {
            code: exit::IO,
            msg: msg.into(),
        }
    }
    pub fn io_err(what: &str, e: io::Error) -> Self {
        Self::io(format!("{what}: {}", e.kind_str()))
    }
    pub fn not_daemon() -> Self {
        Self {
            code: exit::NOT_DAEMON,
            msg: "caller_not_daemon".into(),
        }
    }
}

/// io::Error → a short, static-ish string (no paths from the caller ever
/// reach an io::Error here; this just keeps lines short).
pub trait KindStr {
    fn kind_str(&self) -> String;
}
impl KindStr for io::Error {
    fn kind_str(&self) -> String {
        match self.raw_os_error() {
            Some(libc::ELOOP) => "refused: symlink".into(),
            Some(libc::ENOTDIR) => "refused: not a directory".into(),
            Some(libc::ENOSPC) => "no space left on device".into(),
            _ => self.to_string(),
        }
    }
}

pub type HResult<T> = Result<T, Fail>;

/// Output of a child process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecOut {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// What [`Exec::run_capped`] read. Never stderr: only whether the child
/// wrote any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CappedOut {
    /// The exit code; `None` when the child was killed (the cap or the
    /// timeout) or stopped by a signal.
    pub status: Option<i32>,
    /// At most the cap.
    pub stdout: Vec<u8>,
    /// The child wrote more than the cap: reading stopped there and the
    /// child was killed.
    pub truncated: bool,
    /// The child ran past the timeout and was killed.
    pub timed_out: bool,
    /// The child wrote something to stderr. The bytes went to a sink that
    /// keeps nothing else.
    pub stderr_written: bool,
}

/// Children are spawned by absolute path with `env_clear()`,
/// `PATH=/usr/sbin:/usr/bin:/sbin:/bin`, `LC_ALL=C`, stdin null unless the
/// verb pipes data. Never a shell.
pub trait Exec {
    fn run(&self, prog: &str, args: &[String], stdin: Option<&[u8]>) -> io::Result<ExecOut>;

    /// A bounded read-only run (build pack §4.12): stdin null; at most `cap`
    /// bytes of stdout are read, and past the cap reading stops and the
    /// child is killed (nothing is buffered first); stderr is drained into
    /// a sink that keeps only "wrote something", so the child never blocks
    /// on a full pipe; the child is killed at `timeout`. [`run`] buffers
    /// everything and has no timeout, so a verb that needs the bound must
    /// use this. Default: unsupported (a fake that doesn't model it).
    ///
    /// [`run`]: Exec::run
    fn run_capped(&self, prog: &str, args: &[String], cap: usize, timeout: Duration) -> io::Result<CappedOut> {
        let _ = (prog, args, cap, timeout);
        Err(io::Error::new(io::ErrorKind::Unsupported, "bounded runs are not supported here"))
    }
}

pub struct RealExec;

impl Exec for RealExec {
    fn run(&self, prog: &str, args: &[String], stdin: Option<&[u8]>) -> io::Result<ExecOut> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        if !prog.starts_with('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "program must be absolute",
            ));
        }
        let mut cmd = Command::new(prog);
        cmd.args(args)
            .env_clear()
            .env("PATH", CHILD_PATH)
            .env("LC_ALL", "C")
            .current_dir("/")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd.stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd.spawn()?;
        // Feed stdin from a thread while wait_with_output drains stdout and
        // stderr: a child (psql) that prints more than a pipe buffer while
        // we are still writing would otherwise deadlock (security review #9).
        let writer = match stdin {
            Some(bytes) => {
                let mut sin = child
                    .stdin
                    .take()
                    .ok_or_else(|| io::Error::other("stdin"))?;
                let mut bytes = bytes.to_vec();
                // A child that exits early (psql on a syntax error) closes
                // the pipe; that is its answer, not ours. The copy is wiped
                // after (a `creds put` value).
                Some(std::thread::spawn(move || {
                    let _ = sin.write_all(&bytes);
                    crate::creds::wipe(&mut bytes);
                }))
            }
            None => None,
        };
        let out = child.wait_with_output()?;
        if let Some(w) = writer {
            let _ = w.join();
        }
        Ok(ExecOut {
            status: out.status.code().unwrap_or(-1),
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    fn run_capped(&self, prog: &str, args: &[String], cap: usize, timeout: Duration) -> io::Result<CappedOut> {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        if !prog.starts_with('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "program must be absolute",
            ));
        }
        let mut child = Command::new(prog)
            .args(args)
            .env_clear()
            .env("PATH", CHILD_PATH)
            .env("LC_ALL", "C")
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("pipes"));
        };
        // stdout: read up to cap + 1 bytes, then stop. Dropping the reader
        // closes the pipe, so a child still writing gets EPIPE as well as
        // the kill below.
        let (otx, orx) = mpsc::channel::<(Vec<u8>, bool)>();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(cap as u64 + 1).read_to_end(&mut buf);
            let over = buf.len() > cap;
            buf.truncate(cap);
            let _ = otx.send((buf, over));
        });
        // stderr: drained and thrown away; only "wrote something" is kept.
        let (etx, erx) = mpsc::channel::<bool>();
        std::thread::spawn(move || {
            let mut err = err;
            let mut sink = [0u8; 4096];
            let mut wrote = false;
            loop {
                match err.read(&mut sink) {
                    Ok(0) => break,
                    Ok(_) => wrote = true,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            sink.fill(0);
            let _ = etx.send(wrote);
        });
        let deadline = Instant::now() + timeout;
        let mut stdout: Option<(Vec<u8>, bool)> = None;
        let mut timed_out = false;
        let mut status = loop {
            if stdout.is_none() {
                stdout = orx.try_recv().ok();
            }
            if stdout.as_ref().is_some_and(|(_, over)| *over) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            match child.try_wait() {
                Ok(Some(st)) => break st.code(),
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
            }
        };
        let grace = Duration::from_millis(500);
        let (stdout, truncated) = match stdout.or_else(|| orx.recv_timeout(grace).ok()) {
            Some(r) => r,
            // Something else still holds the pipe: the output is not whole.
            None => {
                status = None;
                (Vec::new(), false)
            }
        };
        let stderr_written = erx.recv_timeout(grace).unwrap_or(false);
        Ok(CappedOut {
            status: if truncated { None } else { status },
            stdout,
            truncated,
            timed_out,
            stderr_written,
        })
    }
}

/// The process table, for the caller walk (§6.2).
pub trait Procs {
    fn parent_pid(&self) -> i32;
    /// A handle that later tells whether this exact process still lives
    /// (a pidfd on Linux). `None` when it is already gone.
    fn hold(&self, pid: i32) -> Option<Box<dyn ProcHandle>>;
    /// `/proc/<pid>/exe` target and that file's owner uid.
    fn exe(&self, pid: i32) -> Option<(PathBuf, u32)>;
    fn ppid_of(&self, pid: i32) -> Option<i32>;
    /// Real uid.
    fn ruid_of(&self, pid: i32) -> Option<u32>;
    /// Session id (`/proc/<pid>/stat` field 6; no ptrace needed).
    fn sid_of(&self, pid: i32) -> Option<i32>;
    /// This process's own session id (`getsid(0)`).
    fn own_sid(&self) -> Option<i32>;
    fn uid_of_user(&self, user: &str) -> Option<u32>;
}

pub trait ProcHandle {
    fn alive(&self) -> bool;
}

pub trait Random {
    fn fill(&self, buf: &mut [u8]) -> io::Result<()>;
}

/// One journal line per call (§12).
pub trait AuditSink {
    fn line(&self, json: &str);
}

/// Fenced scopes' terminal devices (protocol 22,
/// `k2_root_proto::agent_devices`): the session's own terminal as root
/// reads it, and the device program's load and attach. Behind a trait so
/// the fake-box tests never call `bpf()`.
pub trait Devices {
    /// `st_rdev` of the character device `path` names, read by `stat`
    /// (the `/proc/<pid>/fd/0` link is followed to the device); `None`
    /// when it can't be read or isn't a character device.
    fn char_rdev(&self, path: &Path) -> Option<u64>;
    /// Load the program for `own` and attach it to the cgroup open at
    /// `cgroup` (`BPF_F_ALLOW_MULTI`). The program's descriptor is closed
    /// on return: the attachment holds it.
    fn attach(&self, cgroup: &Dir, own: Option<(u32, u32)>) -> Result<(), String>;
    /// How many device programs are attached to the cgroup open at
    /// `cgroup` itself (`BPF_PROG_QUERY`, not the effective ones above it).
    fn programs(&self, cgroup: &Dir) -> Result<u32, String>;
    /// Load the program once and close it (`agents layout`): where this
    /// fails, every fenced scope would be refused.
    fn probe(&self) -> Result<(), String>;
}

/// The kernel's.
pub struct RealDevices;

impl Devices for RealDevices {
    fn char_rdev(&self, path: &Path) -> Option<u64> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let m = std::fs::metadata(path).ok()?;
        m.file_type().is_char_device().then(|| m.rdev())
    }

    #[cfg(target_os = "linux")]
    fn attach(&self, cgroup: &Dir, own: Option<(u32, u32)>) -> Result<(), String> {
        use k2_root_proto::agent_devices::{attach, load, program};
        let prog = load(&program(own))?;
        attach(cgroup.fd(), &prog)
        // `prog` closes here; the attachment keeps the program.
    }

    #[cfg(not(target_os = "linux"))]
    fn attach(&self, _cgroup: &Dir, _own: Option<(u32, u32)>) -> Result<(), String> {
        Err("cgroup device programs are Linux only".into())
    }

    #[cfg(target_os = "linux")]
    fn programs(&self, cgroup: &Dir) -> Result<u32, String> {
        use std::os::fd::AsRawFd;
        const BPF_PROG_QUERY: libc::c_long = 16;
        const BPF_CGROUP_DEVICE: u32 = 6;
        let mut a = [0u8; 128];
        a[0..4].copy_from_slice(&(cgroup.fd().as_raw_fd() as u32).to_le_bytes());
        a[4..8].copy_from_slice(&BPF_CGROUP_DEVICE.to_le_bytes());
        // query_flags 0 (this cgroup's own), prog_ids null, prog_cnt 0: the
        // kernel writes the count back at offset 24.
        // SAFETY: a zeroed, sized `union bpf_attr` the kernel reads and writes.
        let r = unsafe { libc::syscall(libc::SYS_bpf, BPF_PROG_QUERY, a.as_mut_ptr(), a.len() as u32) };
        if r < 0 {
            return Err(format!("querying the cgroup's device programs: {}", std::io::Error::last_os_error()));
        }
        Ok(u32::from_le_bytes([a[24], a[25], a[26], a[27]]))
    }

    #[cfg(not(target_os = "linux"))]
    fn programs(&self, _cgroup: &Dir) -> Result<u32, String> {
        Err("cgroup device programs are Linux only".into())
    }

    #[cfg(target_os = "linux")]
    fn probe(&self) -> Result<(), String> {
        k2_root_proto::agent_devices::load(&k2_root_proto::agent_devices::program(None)).map(drop)
    }

    #[cfg(not(target_os = "linux"))]
    fn probe(&self) -> Result<(), String> {
        Err("cgroup device programs are Linux only".into())
    }
}

pub struct Ctx {
    /// `/` in production; a temp dir in tests.
    pub root: PathBuf,
    /// True in production: chown files to root, chown Stalwart trees, check
    /// owners. False in tests (they never run as root).
    pub real_owners: bool,
    /// The uid whose files count as root's where a check reads an owner
    /// from an open handle (`agents adopt`'s old cgroup): 0 in production;
    /// tests, which never run as root, name the runner's own uid (or
    /// another, to see the refusal).
    pub root_uid: u32,
    pub euid: u32,
    pub arch: &'static str,
    /// The running binary (`/proc/self/exe`).
    pub self_exe: PathBuf,
    /// This build trusts the TEST key (`--features test-keys`).
    pub test_keys: bool,
    /// This build pins a real Sew release (`sew::sew_release_pinned`); while
    /// false the Sew install verbs refuse `sew_not_released`. Tests flip it
    /// to check the release-build refusal.
    pub sew_pinned: bool,
    pub exec: Box<dyn Exec>,
    pub procs: Box<dyn Procs>,
    pub rand: Box<dyn Random>,
    pub audit: Box<dyn AuditSink>,
    /// Fenced scopes' terminal device program (protocol 22).
    pub devices: Box<dyn Devices>,
    /// The kernel checks (protocol 23; where the marker is, on by default once an agent is fenced).
    pub badge: Box<dyn crate::agents_badge::Badge>,
    /// Bytes for stdout (JSON, or the 32-byte KEK).
    pub out: RefCell<Vec<u8>>,
    /// Lock wait (30 s in production).
    pub lock_timeout_ms: u64,
    /// Waits between polls really sleep (production; the real-Postgres
    /// tests). The fake-box tests poll without sleeping.
    pub waits: bool,
    /// How long `agents stop` / `stop-all` wait for a scope's cgroup to go
    /// after `systemctl stop --no-block` before `systemctl kill
    /// --signal=KILL` (12 s in production: the scope's own 10 s
    /// `TimeoutStopUSec` plus room).
    pub agent_stop_wait_ms: u64,
    /// Bytes free on a path's filesystem (statvfs in production; tests
    /// pick an answer). Box prep's disk floor reads it (0.46.3 F5).
    pub free_bytes: fn(&Path) -> Result<u64, String>,
}

impl Ctx {
    /// The binary's context. Nothing here can be redirected at runtime.
    pub fn production() -> Self {
        Ctx {
            root: PathBuf::from("/"),
            real_owners: true,
            root_uid: 0,
            // SAFETY: geteuid has no preconditions.
            euid: unsafe { libc::geteuid() },
            arch: std::env::consts::ARCH,
            self_exe: crate::sys::self_exe(),
            test_keys: cfg!(feature = "test-keys"),
            sew_pinned: k2_root_proto::sew::sew_release_pinned(),
            exec: Box::new(RealExec),
            procs: Box::new(crate::sys::RealProcs),
            rand: Box::new(crate::sys::RealRandom),
            audit: Box::new(crate::sys::SyslogAudit),
            devices: Box::new(RealDevices),
            #[cfg(target_os = "linux")]
            badge: Box::new(crate::badge_sys::RealBadge),
            #[cfg(not(target_os = "linux"))]
            badge: Box::new(crate::agents_badge::NoBadge),
            out: RefCell::new(Vec::new()),
            lock_timeout_ms: 30_000,
            waits: true,
            agent_stop_wait_ms: 12_000,
            free_bytes: crate::mail_data::free_bytes,
        }
    }

    /// A fixed absolute path under the root.
    pub fn p(&self, abs: &str) -> PathBuf {
        self.root.join(abs.trim_start_matches('/'))
    }

    /// The directory handle for a fixed absolute directory.
    pub fn dir(&self, abs: &str) -> io::Result<Dir> {
        Dir::open_beneath(&self.root, abs)
    }

    /// Owner for root-owned files (`None` in tests).
    pub fn root_owner(&self) -> Option<(u32, u32)> {
        self.real_owners.then_some((0, 0))
    }

    pub fn print(&self, bytes: &[u8]) {
        self.out.borrow_mut().extend_from_slice(bytes);
    }

    pub fn print_json(&self, v: &serde_json::Value) {
        self.print(v.to_string().as_bytes());
        self.print(b"\n");
    }

    /// Is the running binary the self-updatable path (not package-owned)?
    pub fn is_canonical_path(&self) -> bool {
        self.self_exe == self.p(HELPER_PATH)
    }

    /// Run a fixed program; non-zero exit is an `Err` with its stderr
    /// (the child's words, trimmed; never our stdin).
    pub fn run_ok(&self, prog: &str, args: &[&str], stdin: Option<&[u8]>) -> HResult<ExecOut> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = self
            .exec
            .run(prog, &args, stdin)
            .map_err(|e| Fail::io(format!("{prog}: {}", e.kind_str())))?;
        if out.status != 0 {
            let err = String::from_utf8_lossy(&out.stderr);
            let err: String = err.trim().chars().take(400).collect();
            return Err(Fail::io(format!("{prog} exit {}: {err}", out.status)));
        }
        Ok(out)
    }
}

/// Root path helper for tests and fixtures.
pub fn under(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}
