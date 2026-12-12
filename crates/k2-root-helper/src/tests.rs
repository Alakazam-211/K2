//! Helper tests over a temp root with fake processes (§14). Nothing here
//! runs sudo, executes a helper as root, writes /etc, /usr/local or
//! /var/lib, or calls the real systemctl. Run as a non-root user.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use k2_root_proto::paths::*;
use k2_root_proto::sig::{encode_payload, trusted_comment};
use k2_root_proto::testsign::{fake_elf, sign_with_test_key};
use k2_root_proto::verbs::{catalog, exit, Class};
use k2_root_proto::version::{format_marker, PROTOCOL};

use crate::ctx::{under, AuditSink, CappedOut, Ctx, Exec, ExecOut, ProcHandle, Procs, Random, RootRun, RootRunOut};
use crate::run;

// ── Fakes ───────────────────────────────────────────────────────────────

/// What running a program does to the temp root.
type Effect = Rc<dyn Fn(&[String])>;

/// A fake program that answers from its argv and the temp root (a fake
/// `sew` that behaves like a given Sew release).
pub(crate) type Program = Rc<dyn Fn(&[String]) -> ExecOut>;

/// A fake program that also reads its stdin (a fake `psql`).
pub(crate) type ProgramIn = Rc<dyn Fn(&[String], Option<&[u8]>) -> ExecOut>;

/// A fake bounded run ([`Exec::run_capped`]): gets the program, argv, cap
/// and timeout the verb asked for (a fake `nft`).
pub(crate) type CappedProgram = Rc<dyn Fn(&str, &[String], usize, std::time::Duration) -> io::Result<CappedOut>>;

/// A fake root command run ([`Exec::run_root`], protocol 25).
pub(crate) type RootProgram = Rc<dyn Fn(&RootRun) -> io::Result<RootRunOut>>;

/// Unix seconds the fake box's clock reads.
pub(crate) const NOW: u64 = 1_800_000_000;

#[derive(Default)]
struct ExecLog {
    /// Every root command run (`exec run`), in order.
    root_runs: Vec<RootRun>,
    /// What a root command does; none = exit 0 with "done" on stdout.
    root: Option<RootProgram>,
    calls: Vec<(String, Vec<String>, Option<Vec<u8>>)>,
    /// `systemctl show … MainPID` answer per unit.
    main_pids: HashMap<String, i32>,
    /// prog → (status, stdout, stderr)
    answers: HashMap<String, ExecOut>,
    /// `systemctl --user -M` fails (no user D-Bus), like a server image.
    no_user_bus: bool,
    /// (prog, an argv token) → answer; the first match wins over `answers`.
    rules: Vec<(String, String, ExecOut)>,
    /// prog → what running it does to the temp root (useradd, usermod, …).
    effects: Vec<(String, Effect)>,
    /// prog → a fake program; when set, it alone answers (after the call is
    /// logged), ahead of `rules`, `answers` and `effects`.
    programs: HashMap<String, Program>,
    /// Like `programs`, with the call's stdin.
    programs_in: HashMap<String, ProgramIn>,
    /// What every bounded run does; none = the program isn't installed.
    capped: Option<CappedProgram>,
}

#[derive(Clone, Default)]
struct FakeExec(Rc<RefCell<ExecLog>>);

impl Exec for FakeExec {
    fn run(&self, prog: &str, args: &[String], stdin: Option<&[u8]>) -> io::Result<ExecOut> {
        let mut log = self.0.borrow_mut();
        log.calls
            .push((prog.to_string(), args.to_vec(), stdin.map(|b| b.to_vec())));
        let via_runuser = prog == RUNUSER && args.iter().any(|a| a == SYSTEMCTL);
        if (prog == SYSTEMCTL || via_runuser) && args.iter().any(|a| a == "MainPID") {
            if prog == SYSTEMCTL && log.no_user_bus && args.iter().any(|a| a == "-M") {
                return Ok(ExecOut {
                    status: 1,
                    stdout: vec![],
                    stderr: b"Transport endpoint is not connected".to_vec(),
                });
            }
            let unit = args.last().cloned().unwrap_or_default();
            return Ok(match log.main_pids.get(&unit) {
                Some(p) => ExecOut {
                    status: 0,
                    stdout: format!("{p}\n").into_bytes(),
                    stderr: vec![],
                },
                None => ExecOut {
                    status: 0,
                    stdout: b"0\n".to_vec(),
                    stderr: vec![],
                },
            });
        }
        if let Some(prog_fn) = log.programs.get(prog).cloned() {
            drop(log);
            return Ok(prog_fn(args));
        }
        if let Some(prog_fn) = log.programs_in.get(prog).cloned() {
            drop(log);
            return Ok(prog_fn(args, stdin));
        }
        let effects: Vec<_> = log
            .effects
            .iter()
            .filter(|(p, _)| p == prog)
            .map(|(_, f)| f.clone())
            .collect();
        let ruled = log
            .rules
            .iter()
            .find(|(p, tok, _)| p == prog && args.iter().any(|a| a == tok))
            .map(|(_, _, o)| o.clone());
        let fallback = log.answers.get(prog).cloned().unwrap_or_default();
        drop(log);
        for f in effects {
            f(args);
        }
        Ok(ruled.unwrap_or(fallback))
    }

    fn run_capped(&self, prog: &str, args: &[String], cap: usize, timeout: std::time::Duration) -> io::Result<CappedOut> {
        let mut log = self.0.borrow_mut();
        log.calls.push((prog.to_string(), args.to_vec(), None));
        let f = log.capped.clone();
        drop(log);
        match f {
            Some(f) => f(prog, args, cap, timeout),
            None => Err(io::Error::new(io::ErrorKind::NotFound, "no such program")),
        }
    }

    fn run_root(&self, run: &RootRun) -> io::Result<RootRunOut> {
        let mut log = self.0.borrow_mut();
        log.root_runs.push(run.clone());
        let f = log.root.clone();
        drop(log);
        match f {
            Some(f) => f(run),
            None => Ok(RootRunOut {
                status: Some(0),
                stdout: k2_root_proto::rootexec::Captured::of(b"done"),
                ..Default::default()
            }),
        }
    }
}

#[derive(Clone)]
struct P {
    exe: PathBuf,
    exe_owner: u32,
    ppid: i32,
    ruid: u32,
    sid: i32,
}

#[derive(Default)]
struct ProcTable {
    parent: i32,
    procs: HashMap<i32, P>,
    dead: HashSet<i32>,
    users: HashMap<String, u32>,
    /// The helper's own session (getsid(0)).
    own_sid: i32,
}

#[derive(Clone, Default)]
struct FakeProcs(Rc<RefCell<ProcTable>>);

struct H(i32, Rc<RefCell<ProcTable>>);
impl ProcHandle for H {
    fn alive(&self) -> bool {
        !self.1.borrow().dead.contains(&self.0)
    }
}

impl Procs for FakeProcs {
    fn parent_pid(&self) -> i32 {
        self.0.borrow().parent
    }
    fn hold(&self, pid: i32) -> Option<Box<dyn ProcHandle>> {
        self.0
            .borrow()
            .procs
            .contains_key(&pid)
            .then(|| Box::new(H(pid, self.0.clone())) as Box<dyn ProcHandle>)
    }
    fn exe(&self, pid: i32) -> Option<(PathBuf, u32)> {
        self.0
            .borrow()
            .procs
            .get(&pid)
            .map(|p| (p.exe.clone(), p.exe_owner))
    }
    fn ppid_of(&self, pid: i32) -> Option<i32> {
        self.0.borrow().procs.get(&pid).map(|p| p.ppid)
    }
    fn ruid_of(&self, pid: i32) -> Option<u32> {
        self.0.borrow().procs.get(&pid).map(|p| p.ruid)
    }
    fn sid_of(&self, pid: i32) -> Option<i32> {
        self.0.borrow().procs.get(&pid).map(|p| p.sid)
    }
    fn own_sid(&self) -> Option<i32> {
        Some(self.0.borrow().own_sid)
    }
    fn uid_of_user(&self, user: &str) -> Option<u32> {
        self.0.borrow().users.get(user).copied()
    }
}

struct CountRandom(RefCell<u8>);
impl Random for CountRandom {
    fn fill(&self, buf: &mut [u8]) -> io::Result<()> {
        let mut n = self.0.borrow_mut();
        for b in buf.iter_mut() {
            *n = n.wrapping_add(1);
            *b = *n;
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
struct MemAudit(Rc<RefCell<Vec<String>>>);
impl AuditSink for MemAudit {
    fn line(&self, json: &str) {
        self.0.borrow_mut().push(json.to_string());
    }
}

/// What the fake device-program side saw and answers (protocol 22).
struct DevLog {
    /// `st_rdev` per path read (the `/proc/<pid>/fd/0` the helper stats);
    /// a path not here is no character device.
    rdev: HashMap<PathBuf, u64>,
    /// Every attach: the cgroup folder (its device and inode, from the
    /// handle) and the own pty the program was made for.
    attached: Vec<((u64, u64), Option<(u32, u32)>)>,
    /// `Some(why)`: the attach fails.
    fail: Option<String>,
    /// `Some(why)`: the probe load fails (`agents layout`).
    probe_fail: Option<String>,
}

#[derive(Clone)]
struct FakeDevices(Rc<RefCell<DevLog>>);

impl crate::ctx::Devices for FakeDevices {
    fn char_rdev(&self, path: &Path) -> Option<u64> {
        self.0.borrow().rdev.get(path).copied()
    }
    fn attach(&self, cgroup: &crate::fsx::Dir, own: Option<(u32, u32)>) -> Result<(), String> {
        let st = cgroup.stat_self().map_err(|e| e.to_string())?;
        let mut log = self.0.borrow_mut();
        if let Some(why) = log.fail.clone() {
            return Err(why);
        }
        log.attached.push(((st.st_dev as u64, st.st_ino as u64), own));
        Ok(())
    }
    fn programs(&self, cgroup: &crate::fsx::Dir) -> Result<u32, String> {
        let st = cgroup.stat_self().map_err(|e| e.to_string())?;
        let at = (st.st_dev as u64, st.st_ino as u64);
        Ok(self.0.borrow().attached.iter().filter(|(d, _)| *d == at).count() as u32)
    }
    fn probe(&self) -> Result<(), String> {
        self.0.borrow().probe_fail.clone().map_or(Ok(()), Err)
    }
}


/// What the fake kernel checks side saw and answers (protocol 23).
#[derive(Default)]
struct BadgeLog {
    /// Every call, in order ("preflight", "load", "unload", "enrol", ...).
    calls: Vec<String>,
    /// `Some`: preflight fails with it.
    preflight_fail: Option<crate::agents_badge::Off>,
    /// `Some`: the load fails with it (nothing left pinned).
    load_fail: Option<crate::agents_badge::Off>,
    pinned: bool,
    /// What a good load records.
    rec: crate::agents_badge::Loaded,
    /// Overrides for what health reads (else the record's own ids).
    health_links: Option<std::collections::BTreeMap<String, (u32, u32)>>,
    health_misses: Option<std::collections::BTreeMap<String, u64>>,
    health_fail: Option<crate::agents_badge::Off>,
    counters: (u64, u64, u64),
    scope_agent: std::collections::BTreeMap<u64, u32>,
    tags: std::collections::BTreeMap<u32, u32>,
    allow: std::collections::BTreeSet<[u8; 16]>,
    fd0: HashMap<u32, crate::agents_badge::Fd0>,
    host_pts: Option<u64>,
    /// What the open descriptor's fstat says (else the stat's).
    fstat: Option<crate::agents_badge::Fd0>,
    enrol_fail: Option<String>,
    home: Option<String>,
    fs_magic: Option<i64>,
    /// `Some`: the session-start rows fail with it.
    session_fail: Option<crate::agents_badge::Off>,
    /// `Some`: the own-terminal open from inside the scope fails with it.
    own_fail: Option<crate::agents_badge::Off>,
    /// The scopes `k2b_dev` is attached to (an enrolment attaches it; only
    /// an unload takes it off, as on the kernel).
    dev_on: std::collections::BTreeSet<u64>,
    /// The state file can't be written from the own-terminal check on (a
    /// directory in its place: a write fails even as root).
    state_breaks_at_own: bool,
    /// `Some(n)`: `ALLOW_SOCK` holds at most n entries (as the kernel's
    /// map: an add past it fails with "full").
    allow_cap: Option<usize>,
    /// Protocol 26: each entry's flags (the record flag), beside `scope_agent`.
    scope_flags: std::collections::BTreeMap<u64, u32>,
    /// Protocol 26: what health reads for the record counters.
    recorded: [u64; 4],
    /// Protocol 26: the state file can't be written from the fd 0 stat on
    /// (a record enrolment reads no own-terminal check).
    state_breaks_at_fd0: bool,
    /// Protocol 26: `Some`: `set_allow` fails with it (nothing changed).
    allow_fail: Option<String>,
    /// Protocol 26: `Some`: `detach_dev` fails with it.
    detach_fail: Option<String>,
    /// Protocol 26: the scopes `detach_dev` took k2b_dev off.
    detached: Vec<u64>,
    /// Protocol 26: an entry dropped while k2b_dev was still on its scope
    /// (an entry-less k2b_dev refuses: must never happen).
    entry_dropped_under_dev: Vec<u64>,
}

#[derive(Clone)]
struct FakeBadge(Rc<RefCell<BadgeLog>>);

struct FakeTty(crate::agents_badge::Fd0);
impl crate::agents_badge::HeldTty for FakeTty {
    fn fstat(&self) -> crate::agents_badge::Fd0 {
        self.0
    }
}

impl crate::agents_badge::Badge for FakeBadge {
    fn preflight(&self, _: &Ctx) -> Result<crate::agents_badge::Plan, crate::agents_badge::Off> {
        let mut l = self.0.borrow_mut();
        l.calls.push("preflight".into());
        l.preflight_fail.clone().map_or(Ok(crate::agents_badge::Plan::default()), Err)
    }
    fn load(&self, _: &Ctx, _: &crate::agents_badge::Plan) -> Result<crate::agents_badge::Loaded, crate::agents_badge::Off> {
        let mut l = self.0.borrow_mut();
        l.calls.push("load".into());
        if let Some(o) = l.load_fail.clone() {
            return Err(o);
        }
        l.pinned = true;
        let mut rec = l.rec.clone();
        rec.baseline = l.counters;
        Ok(rec)
    }
    fn unload(&self, _: &Ctx, tags: &[String]) -> crate::agents_badge::Unloaded {
        let mut l = self.0.borrow_mut();
        l.calls.push(format!("unload {}", tags.join(",")));
        let detached = l.scope_agent.len() as u64;
        l.pinned = false;
        l.scope_agent.clear();
        l.scope_flags.clear();
        l.allow.clear();
        l.dev_on.clear();
        crate::agents_badge::Unloaded { detached, ..Default::default() }
    }
    fn pinned(&self, _: &Ctx) -> bool {
        self.0.borrow().pinned
    }
    fn health(&self, _: &Ctx) -> Result<crate::agents_badge::Health, crate::agents_badge::Off> {
        let l = self.0.borrow();
        if let Some(o) = l.health_fail.clone() {
            return Err(o);
        }
        if !l.pinned {
            return Err(crate::agents_badge::Off::new(k2_root_proto::agent_badge::Reason::TaggerFault, "nothing pinned"));
        }
        Ok(crate::agents_badge::Health {
            links: l.health_links.clone().unwrap_or_else(|| l.rec.links.clone()),
            misses: l.health_misses.clone().unwrap_or_else(|| l.rec.misses.clone()),
            counters: l.counters,
            scopes: l.scope_agent.keys().copied().collect(),
            recorded: l.recorded,
        })
    }
    fn fd0(&self, ctx: &Ctx, pid: u32) -> Option<crate::agents_badge::Fd0> {
        let mut l = self.0.borrow_mut();
        l.calls.push(format!("stat fd0 {pid}"));
        if l.state_breaks_at_fd0 {
            let state = ctx.p(k2_root_proto::agent_badge::STATE_FILE);
            let _ = std::fs::remove_file(&state);
            std::fs::create_dir_all(&state).expect("a directory where the state file goes");
        }
        l.fd0.get(&pid).copied()
    }
    fn host_pts_dev(&self, _: &Ctx) -> Option<u64> {
        self.0.borrow().host_pts
    }
    fn open_fd0(&self, _: &Ctx, pid: u32) -> Result<Box<dyn crate::agents_badge::HeldTty>, String> {
        let mut l = self.0.borrow_mut();
        l.calls.push(format!("open fd0 {pid}"));
        let st = l.fstat.or_else(|| l.fd0.get(&pid).copied()).ok_or("no fd 0")?;
        Ok(Box::new(FakeTty(st)))
    }
    fn enrol(&self, _: &Ctx, _: &crate::fsx::Dir, scope: u64, agent: u32, flags: u32, pty: Option<u32>) -> Result<(), String> {
        let mut l = self.0.borrow_mut();
        match (flags, pty) {
            (0, Some(n)) => l.calls.push(format!("enrol {agent} {n}")),
            _ => l.calls.push(format!("enrol {agent} flags {flags} pty {pty:?}")),
        }
        if let Some(e) = l.enrol_fail.clone() {
            // As the kernel's order: the entry first, the tag, then the attach that failed.
            l.scope_agent.insert(scope, agent);
            l.scope_flags.insert(scope, flags);
            return Err(e);
        }
        l.scope_agent.insert(scope, agent);
        l.scope_flags.insert(scope, flags);
        if let Some(n) = pty {
            l.tags.insert(n, agent);
        }
        l.dev_on.insert(scope);
        Ok(())
    }
    fn detach_dev(&self, _: &Ctx, cgroup: &crate::fsx::Dir) -> Result<u64, String> {
        let scope = cgroup.stat_self().map_err(|e| e.to_string())?.st_ino as u64;
        let mut l = self.0.borrow_mut();
        l.calls.push("detach dev".into());
        if let Some(e) = l.detach_fail.clone() {
            return Err(e);
        }
        l.detached.push(scope);
        Ok(u64::from(l.dev_on.remove(&scope)))
    }
    fn unenrol(&self, _: &Ctx, scope: u64, pty: Option<u32>) {
        let mut l = self.0.borrow_mut();
        l.calls.push(format!("unenrol {pty:?}"));
        if l.dev_on.contains(&scope) && l.scope_flags.get(&scope).is_some_and(|f| *f != 0) {
            l.entry_dropped_under_dev.push(scope);
        }
        l.scope_agent.remove(&scope);
        l.scope_flags.remove(&scope);
        if let Some(n) = pty {
            l.tags.insert(n, 0);
        }
    }
    fn set_allow(&self, _: &Ctx, remove: &[[u8; 16]], add: &[[u8; 16]]) -> Result<(), String> {
        let mut l = self.0.borrow_mut();
        l.calls.push(format!("allow -{} +{}", remove.len(), add.len()));
        if let Some(e) = l.allow_fail.clone() {
            return Err(e);
        }
        for k in remove {
            l.allow.remove(k);
        }
        for k in add {
            if l.allow_cap.is_some_and(|cap| !l.allow.contains(k) && l.allow.len() >= cap) {
                return Err("allow_sock full: E2BIG".into());
            }
            l.allow.insert(*k);
        }
        Ok(())
    }
    fn home_of(&self, _: &str) -> Option<String> {
        self.0.borrow().home.clone()
    }
    fn fs_magic(&self, _: &crate::fsx::Dir) -> Option<i64> {
        self.0.borrow().fs_magic
    }
    fn own_terminal_check(&self, ctx: &Ctx, _: &crate::fsx::Dir, pty: u32) -> Result<(), crate::agents_badge::Off> {
        let mut l = self.0.borrow_mut();
        l.calls.push(format!("own terminal {pty}"));
        if l.state_breaks_at_own {
            let state = ctx.p(k2_root_proto::agent_badge::STATE_FILE);
            let _ = std::fs::remove_file(&state);
            std::fs::create_dir_all(&state).expect("a directory where the state file goes");
        }
        l.own_fail.clone().map_or(Ok(()), Err)
    }
    fn session_check(&self, _: &Ctx) -> Result<(), crate::agents_badge::Off> {
        let mut l = self.0.borrow_mut();
        l.calls.push("session rows".into());
        l.session_fail.clone().map_or(Ok(()), Err)
    }
}

const DAEMON_PID: i32 = 4242;
const AGENT_PID: i32 = 5151;
const SUDO_PID: i32 = 6000;
const K2_UID: u32 = 1001;

pub(crate) struct T {
    _dir: tempfile::TempDir,
    root: PathBuf,
    pub(crate) ctx: Ctx,
    exec: FakeExec,
    procs: FakeProcs,
    audit: MemAudit,
    devices: FakeDevices,
    badge: FakeBadge,
}

/// A plain box for the tests beside this file (`server_home_tests.rs`).
pub(crate) fn home_box() -> T {
    box_root()
}

fn mkdirs(root: &Path, dirs: &[&str]) {
    for d in dirs {
        std::fs::create_dir_all(under(root, d)).unwrap();
    }
}

/// A temp root shaped like a provisioned box: daemon.toml for user k2 /
/// k2-daemon.service, the helper installed, a daemon (pid 4242) whose
/// child is an agent (pid 5151). By default the caller is the daemon via
/// `sudo` as the parent.
fn box_root() -> T {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    mkdirs(
        &root,
        &[
            "/etc/k2-root-helper",
            "/etc/systemd/system",
            "/etc/sudoers.d",
            "/usr/local/libexec",
            "/usr/local/bin",
            "/var/lib",
            "/var/log",
            "/run",
        ],
    );
    // A provisioned box's system dirs are root's 0755, whatever umask this
    // test runs under (K2 Compute's walled jobs run with `UMask=0002`, so
    // `create_dir_all` alone makes them group-writable, and every verb that
    // checks a directory's mode — `helper cli-refresh` first — refuses it).
    for d in [
        // The box's root itself: `exec run` walks a program's path from it.
        "/",
        "/etc",
        "/etc/k2-root-helper",
        "/etc/systemd",
        "/etc/systemd/system",
        "/etc/sudoers.d",
        "/usr",
        "/usr/local",
        "/usr/local/libexec",
        "/usr/local/bin",
        "/var",
        "/var/lib",
        "/var/log",
        "/run",
    ] {
        std::fs::set_permissions(under(&root, d), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let toml = "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n";
    std::fs::write(under(&root, DAEMON_TOML), toml).unwrap();
    std::fs::set_permissions(
        under(&root, DAEMON_TOML),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    std::fs::write(
        under(&root, HELPER_PATH),
        fake_elf("x86_64", "old helper bytes"),
    )
    .unwrap();
    std::fs::set_permissions(
        under(&root, HELPER_PATH),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let exec = FakeExec::default();
    exec.0
        .borrow_mut()
        .main_pids
        .insert("k2-daemon.service".into(), DAEMON_PID);
    let procs = FakeProcs::default();
    {
        let mut t = procs.0.borrow_mut();
        t.users.insert("k2".into(), K2_UID);
        t.procs.insert(
            DAEMON_PID,
            P {
                exe: "/home/k2/.local/bin/k2-daemon".into(),
                exe_owner: K2_UID,
                ppid: 1,
                ruid: K2_UID,
                // systemd makes a service's main process a session leader.
                sid: DAEMON_PID,
            },
        );
        t.procs.insert(
            AGENT_PID,
            P {
                exe: "/usr/bin/bash".into(),
                exe_owner: 0,
                ppid: DAEMON_PID,
                ruid: K2_UID,
                // A terminal: the daemon's PTY spawn setsid()s it.
                sid: AGENT_PID,
            },
        );
        t.procs.insert(
            SUDO_PID,
            P {
                exe: "/usr/bin/sudo".into(),
                exe_owner: 0,
                ppid: DAEMON_PID,
                ruid: K2_UID,
                // The daemon's own sudo inherits the daemon's session.
                sid: DAEMON_PID,
            },
        );
        t.parent = SUDO_PID;
        t.own_sid = DAEMON_PID;
    }
    let audit = MemAudit::default();
    let devices = FakeDevices(Rc::new(RefCell::new(DevLog { rdev: HashMap::new(), attached: Vec::new(), fail: None, probe_fail: None })));
    let badge = FakeBadge(Rc::new(RefCell::new(BadgeLog::default())));
    let ctx = Ctx {
        root: root.clone(),
        real_owners: false,
        // SAFETY: getuid has no preconditions.
        root_uid: unsafe { libc::getuid() },
        euid: 0,
        arch: "x86_64",
        self_exe: under(&root, HELPER_PATH),
        test_keys: true,
        sew_pinned: k2_root_proto::sew::sew_release_pinned(),
        exec: Box::new(exec.clone()),
        procs: Box::new(procs.clone()),
        rand: Box::new(CountRandom(RefCell::new(0))),
        audit: Box::new(audit.clone()),
        devices: Box::new(devices.clone()),
        badge: Box::new(badge.clone()),
        out: RefCell::new(Vec::new()),
        lock_timeout_ms: 300,
        waits: false,
        agent_stop_wait_ms: 300,
        // Plenty by default; the disk-floor tests pick less.
        free_bytes: |_| Ok(u64::MAX),
        now: || NOW,
    };
    T {
        _dir: dir,
        root,
        ctx,
        exec,
        procs,
        audit,
        devices,
        badge,
    }
}

impl T {
    fn call(&self, args: &[&str]) -> crate::Outcome {
        run(&self.ctx, args, io::empty())
    }
    fn call_in(&self, args: &[&str], stdin: &[u8]) -> crate::Outcome {
        run(&self.ctx, args, stdin)
    }
    pub(crate) fn p(&self, abs: &str) -> PathBuf {
        under(&self.root, abs)
    }
    /// The caller is the agent (a child of the daemon) via sudo.
    fn as_agent(&self) {
        let mut t = self.procs.0.borrow_mut();
        t.procs.get_mut(&SUDO_PID).unwrap().ppid = AGENT_PID;
    }
    /// The caller is the daemon's main process again.
    fn as_daemon(&self) {
        let mut t = self.procs.0.borrow_mut();
        t.procs.get_mut(&SUDO_PID).unwrap().ppid = DAEMON_PID;
    }
    fn calls(&self) -> Vec<(String, Vec<String>, Option<Vec<u8>>)> {
        self.exec.0.borrow().calls.clone()
    }
    fn non_query_calls(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|(p, a, _)| !(p == SYSTEMCTL && a.iter().any(|x| x == "MainPID")))
            .map(|(p, a, _)| format!("{p} {}", a.join(" ")))
            .collect()
    }
}

fn ok(o: &crate::Outcome) {
    assert_eq!(o.code, exit::OK, "stderr: {}", o.stderr);
}

/// A reader that fails the test if it is read at all.
struct NoRead;
impl io::Read for NoRead {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("stdin read for a verb that takes none");
    }
}

// ── Core rules ──────────────────────────────────────────────────────────

#[test]
fn refused_argv_exits_2_reads_no_stdin_and_is_audited() {
    let t = box_root();
    let o = run(&t.ctx, &["mail", "remove", "/var/lib/stalwart"], NoRead);
    assert_eq!(o.code, exit::ARGV);
    assert!(
        !o.stderr.contains("/var/lib"),
        "caller bytes never echoed: {}",
        o.stderr
    );
    let a = t.audit.0.borrow();
    assert!(a.last().unwrap().contains("refused-argv"));
    // Verbs without stdin never read it.
    drop(a);
    let o = run(&t.ctx, &["mail", "usage"], NoRead);
    assert_eq!(o.code, exit::OK, "{}", o.stderr);
}

#[test]
fn stdin_over_the_cap_is_refused() {
    let t = box_root();
    let big = vec![b'a'; k2_root_proto::verbs::CAP_TEMPLATE + 1];
    let o = t.call_in(&["mail", "render-unit"], &big);
    assert_eq!(o.code, exit::ARGV);
    assert_eq!(o.stderr, "stdin too large");
    assert!(!t.p(STALWART_UNIT_PATH).exists());
}

#[test]
fn only_version_runs_without_root() {
    let mut t = box_root();
    t.ctx.euid = 1000;
    ok(&t.call(&["helper", "version"]));
    let o = t.call(&["mail", "usage"]);
    assert_eq!(o.code, exit::STATE);
}

#[test]
fn version_json_and_marker() {
    let t = box_root();
    let o = t.call(&["helper", "version"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["name"], "k2-root-helper");
    assert_eq!(v["protocol"], PROTOCOL);
    assert_eq!(v["version"], crate::core::VERSION);
    assert_eq!(v["packageOwned"], false);
    assert_eq!(v["namespaces"]["keep"], true);
    assert_eq!(v["daemons"][0]["unit"], "k2-daemon.service");
    assert!(v["stalwartPinSha256"]
        .as_str()
        .is_some_and(|s| s.len() == 64));
    assert!(v["keyIds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|k| k == k2_root_proto::keys::TEST_KEY.key_id));
    // The compiled-in marker is exactly the proto format.
    let arch = std::env::consts::ARCH;
    assert_eq!(
        crate::BUILD_MARKER,
        format_marker(crate::core::VERSION, PROTOCOL, arch)
    );
}

#[test]
fn every_daemon_verb_refuses_a_non_daemon_caller_with_77_and_no_effect() {
    let t = box_root();
    t.as_agent();
    for v in catalog().into_iter().filter(|v| v.class() == Class::Daemon) {
        let argv = v.argv();
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        let o = t.call_in(&refs, b"");
        assert_eq!(o.code, exit::NOT_DAEMON, "{argv:?}: {}", o.stderr);
        assert_eq!(o.stderr, "caller_not_daemon");
    }
    assert!(
        t.non_query_calls().is_empty(),
        "no child ran: {:?}",
        t.non_query_calls()
    );
    let audit = t.audit.0.borrow();
    assert!(audit.iter().all(|l| l.contains("caller_not_daemon")));
}

#[test]
fn every_open_verb_runs_for_an_agent() {
    let t = box_root();
    t.as_agent();
    for args in [
        &["helper", "version"][..],
        &["mail", "usage"],
        &["mail", "systemctl", "restart"],
        &["keep", "status"],
        &["keep", "gen", "get"],
    ] {
        let o = t.call(args);
        ok(&o);
    }
}

// ── Caller walk fixtures (§6.2) ─────────────────────────────────────────

fn snapshot_call(t: &T) -> i32 {
    // A daemon verb with no side effect beyond a refusal on state.
    t.call(&["keep", "gen", "bump"]).code
}

#[test]
fn caller_walk_shapes() {
    // sudo as the parent (PAM session): helper ← sudo ← daemon.
    let t = box_root();
    assert_eq!(snapshot_call(&t), exit::OK);

    // sudo exec'd directly: the helper's parent IS the daemon.
    let t = box_root();
    t.procs.0.borrow_mut().parent = DAEMON_PID;
    assert_eq!(snapshot_call(&t), exit::OK);

    // use_pty: helper ← sudo monitor ← sudo ← daemon (two hops).
    let t = box_root();
    {
        let mut p = t.procs.0.borrow_mut();
        p.procs.insert(
            6001,
            P {
                exe: "/usr/bin/sudo".into(),
                exe_owner: 0,
                ppid: SUDO_PID,
                ruid: 0,
                // sudo's use_pty monitor setsid()s.
                sid: 6001,
            },
        );
        p.parent = 6001;
    }
    assert_eq!(snapshot_call(&t), exit::OK);

    // sudo-rs.
    let t = box_root();
    t.procs.0.borrow_mut().procs.get_mut(&SUDO_PID).unwrap().exe = "/usr/bin/sudo-rs".into();
    assert_eq!(snapshot_call(&t), exit::OK);

    // A "sudo" that is not root-owned is not stepped over.
    let t = box_root();
    t.procs
        .0
        .borrow_mut()
        .procs
        .get_mut(&SUDO_PID)
        .unwrap()
        .exe_owner = K2_UID;
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // Four sudo hops: more than 3 is never walked to the daemon.
    let t = box_root();
    {
        let mut p = t.procs.0.borrow_mut();
        p.procs.insert(
            6001,
            P {
                exe: "/usr/bin/sudo".into(),
                exe_owner: 0,
                ppid: SUDO_PID,
                ruid: 0,
                // sudo's use_pty monitor setsid()s.
                sid: 6001,
            },
        );
        p.procs.insert(
            6002,
            P {
                exe: "/usr/bin/sudo".into(),
                exe_owner: 0,
                ppid: 6001,
                ruid: 0,
                sid: 6002,
            },
        );
        p.procs.insert(
            6003,
            P {
                exe: "/usr/bin/sudo".into(),
                exe_owner: 0,
                ppid: 6002,
                ruid: 0,
                sid: 6003,
            },
        );
        p.parent = 6003;
    }
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // Security review #1: a K2 shell tab (a direct, setsid'd child of the
    // daemon) that `exec sudo …`: sudo's parent IS the daemon, but sudo is
    // in the tab's session, not the daemon's.
    let t = box_root();
    {
        let mut p = t.procs.0.borrow_mut();
        let sudo = p.procs.get_mut(&SUDO_PID).unwrap();
        sudo.sid = SUDO_PID;
    }
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);
    // Same tab exec'ing the helper through sudo's exec shape (no sudo
    // left in the chain): the helper itself is in the tab's session.
    let t = box_root();
    {
        let mut p = t.procs.0.borrow_mut();
        p.parent = DAEMON_PID;
        p.own_sid = 7777;
    }
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // The agent (a child of the daemon).
    let t = box_root();
    t.as_agent();
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // pid reuse: the held process died during the check.
    let t = box_root();
    t.procs.0.borrow_mut().dead.insert(DAEMON_PID);
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // Right pid, wrong uid (not a configured daemon user).
    let t = box_root();
    t.procs
        .0
        .borrow_mut()
        .procs
        .get_mut(&DAEMON_PID)
        .unwrap()
        .ruid = 0;
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // The unit isn't running (MainPID 0).
    let t = box_root();
    t.exec.0.borrow_mut().main_pids.clear();
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // Missing daemon.toml.
    let t = box_root();
    std::fs::remove_file(t.p(DAEMON_TOML)).unwrap();
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // Group-writable daemon.toml.
    let t = box_root();
    std::fs::set_permissions(t.p(DAEMON_TOML), std::fs::Permissions::from_mode(0o664)).unwrap();
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);

    // daemon.toml as a symlink.
    let t = box_root();
    std::fs::rename(t.p(DAEMON_TOML), t.p("/etc/k2-root-helper/real.toml")).unwrap();
    symlink(t.p("/etc/k2-root-helper/real.toml"), t.p(DAEMON_TOML)).unwrap();
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);
}

#[test]
fn user_scope_units_are_asked_through_the_user_manager() {
    let t = box_root();
    let toml = "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"user\"\n";
    std::fs::write(t.p(DAEMON_TOML), toml).unwrap();
    assert_eq!(snapshot_call(&t), exit::OK);
    let calls = t.calls();
    let show = calls
        .iter()
        .find(|(p, a, _)| p == SYSTEMCTL && a.iter().any(|x| x == "MainPID"))
        .unwrap();
    assert_eq!(
        show.1,
        vec![
            "--user",
            "-M",
            "k2@",
            "show",
            "-p",
            "MainPID",
            "--value",
            "--",
            "k2-daemon.service"
        ]
    );
}

#[test]
fn user_scope_falls_back_to_the_private_socket_without_a_user_bus() {
    let t = box_root();
    let toml = "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"user\"\n";
    std::fs::write(t.p(DAEMON_TOML), toml).unwrap();
    t.exec.0.borrow_mut().no_user_bus = true;
    assert_eq!(snapshot_call(&t), exit::OK);
    let calls = t.calls();
    let fallback = calls
        .iter()
        .find(|(p, a, _)| p == RUNUSER && a.iter().any(|x| x == "MainPID"))
        .expect("runuser fallback ran");
    assert_eq!(
        fallback.1,
        vec![
            "-u",
            "k2",
            "--",
            "/usr/bin/env",
            "XDG_RUNTIME_DIR=/run/user/1001",
            "/usr/bin/systemctl",
            "--user",
            "show",
            "-p",
            "MainPID",
            "--value",
            "--",
            "k2-daemon.service"
        ]
    );
    // An agent is still refused through the fallback.
    t.as_agent();
    assert_eq!(snapshot_call(&t), exit::NOT_DAEMON);
}

// ── mail ────────────────────────────────────────────────────────────────

#[test]
fn render_unit_and_dropin_write_canned_bytes() {
    let t = box_root();
    let pw = "0123456789abcdef".repeat(4);
    ok(&t.call_in(&["mail", "render-unit"], pw.as_bytes()));
    let unit = std::fs::read_to_string(t.p(STALWART_UNIT_PATH)).unwrap();
    assert_eq!(unit, k2_root_proto::templates::systemd_unit(Some(&pw)));
    let mode = std::fs::metadata(t.p(STALWART_UNIT_PATH))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    // The password never reaches the audit line.
    assert!(t.audit.0.borrow().iter().all(|l| !l.contains(&pw)));

    ok(&t.call_in(&["mail", "render-unit"], b""));
    assert_eq!(
        std::fs::read_to_string(t.p(STALWART_UNIT_PATH)).unwrap(),
        k2_root_proto::templates::systemd_unit(None)
    );

    for bad in [
        &b"xyz"[..],
        "A".repeat(64).as_bytes(),
        format!("{}\n", "a".repeat(63)).as_bytes(),
        "a".repeat(65).as_bytes(),
    ] {
        let o = t.call_in(&["mail", "render-unit"], bad);
        assert_eq!(o.code, exit::ARGV, "{bad:?}");
    }

    // drop-in needs its dir (mkdir first, as before).
    assert_ne!(t.call(&["mail", "render-dropin"]).code, exit::OK);
    ok(&t.call(&["mail", "mkdir", "dropin-dir"]));
    ok(&t.call(&["mail", "render-dropin"]));
    assert_eq!(
        std::fs::read_to_string(t.p(STALWART_DROPIN_PATH)).unwrap(),
        k2_root_proto::templates::hardening_dropin()
    );
    let mode = std::fs::metadata(t.p(STALWART_DROPIN_PATH))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o644);
}

#[test]
fn render_unit_refuses_a_symlink_at_the_unit_path() {
    let t = box_root();
    std::fs::write(t.p("/etc/victim"), b"keep").unwrap();
    symlink(t.p("/etc/victim"), t.p(STALWART_UNIT_PATH)).unwrap();
    assert_ne!(t.call_in(&["mail", "render-unit"], b"").code, exit::OK);
    assert_eq!(std::fs::read(t.p("/etc/victim")).unwrap(), b"keep");
}

#[test]
fn mkdir_chown_remove_follow_no_links() {
    let t = box_root();
    ok(&t.call(&["mail", "mkdir", "data"]));
    ok(&t.call(&["mail", "mkdir", "data"])); // idempotent
    let mode = std::fs::metadata(t.p(STALWART_DATA_DIR))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o750, "Stalwart's data dir is Stalwart's alone");
    std::fs::write(t.p("/var/lib/stalwart/f"), b"x").unwrap();
    ok(&t.call(&["mail", "chown", "data"]));

    // A link planted inside the data dir stops chown (never followed).
    symlink("/etc/shadow", t.p("/var/lib/stalwart/link")).unwrap();
    assert_eq!(t.call(&["mail", "chown", "data"]).code, exit::STATE);
    std::fs::remove_file(t.p("/var/lib/stalwart/link")).unwrap();

    // A link AT the target: mkdir/chown/remove refuse.
    std::fs::create_dir_all(t.p("/srv/elsewhere")).unwrap();
    symlink(t.p("/srv/elsewhere"), t.p(STALWART_LOG_DIR)).unwrap();
    assert_eq!(t.call(&["mail", "mkdir", "log"]).code, exit::STATE);
    assert_eq!(t.call(&["mail", "remove", "log"]).code, exit::STATE);
    assert!(t.p("/srv/elsewhere").exists());

    // remove data: gone.
    ok(&t.call(&["mail", "remove", "data"]));
    assert!(!t.p(STALWART_DATA_DIR).exists());
    ok(&t.call(&["mail", "remove", "data"])); // missing is fine
}

fn mode_of(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
}

/// Set `mode` exactly and check it took, so a fixture that could not be
/// built fails here, not as a weaker test. (Fixtures carry no setgid bit:
/// sandboxed test runners refuse to set one, `RestrictSUIDSGID`. The
/// setgid cases are [`tightened_mode_clears_setgid_group_write_and_others`].)
fn set_mode(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    assert_eq!(mode_of(p), mode, "fixture mode for {p:?}");
}

fn json_of(o: &crate::Outcome) -> serde_json::Value {
    ok(o);
    serde_json::from_slice(&o.stdout).unwrap()
}

/// The rule `mail tighten` applies to every dir and file: `mode & 0750`.
/// A 2775 dir (setgid, group-writable) ends at 0750 and a 664 file at 0640;
/// what already fits is left alone.
#[test]
fn tightened_mode_clears_setgid_group_write_and_others() {
    use crate::mail::tightened_mode;
    for (from, to) in [
        (0o2775, Some(0o750)),
        (0o2770, Some(0o750)),
        (0o4755, Some(0o750)),
        (0o1777, Some(0o750)),
        (0o775, Some(0o750)),
        (0o755, Some(0o750)),
        (0o664, Some(0o640)),
        (0o644, Some(0o640)),
        (0o666, Some(0o640)),
        (0o750, None),
        (0o640, None),
        (0o600, None),
        (0o700, None),
    ] {
        assert_eq!(tightened_mode(from), to, "{from:o}");
    }
    // The file-type bits of a stat's mode never leak into the answer.
    assert_eq!(tightened_mode(0o040000 | 0o2775), Some(0o750));
    assert_eq!(tightened_mode(0o100000 | 0o664), Some(0o640));
}

/// Protocol 17: Stalwart's config, data and log dirs are made (and left)
/// 0750; the systemd drop-in dir stays 0755. An existing group-writable dir
/// comes back at exactly 0750 (an exact `fchmod`: a setgid bit goes too).
#[test]
fn mkdir_makes_stalwart_dirs_0750_and_the_dropin_dir_0755() {
    let t = box_root();
    for (target, path, want) in [
        ("config", STALWART_CONFIG_DIR, 0o750),
        ("data", STALWART_DATA_DIR, 0o750),
        ("log", STALWART_LOG_DIR, 0o750),
        ("dropin-dir", STALWART_DROPIN_DIR, 0o755),
    ] {
        ok(&t.call(&["mail", "mkdir", target]));
        assert_eq!(mode_of(&t.p(path)), want, "{target}");
    }
    set_mode(&t.p(STALWART_CONFIG_DIR), 0o775);
    ok(&t.call(&["mail", "mkdir", "config"]));
    assert_eq!(mode_of(&t.p(STALWART_CONFIG_DIR)), 0o750);
}

/// Protocol 17: `mail tighten` brings a tree like the fleet's (775 / 755
/// dirs, 664 / 644 files) to dirs 0750 and files 0640, keeps a 0600 key at
/// 0600, never follows a link, and changes nothing on a second run.
#[test]
fn tighten_clears_group_write_and_others_and_is_idempotent() {
    let t = box_root();
    for target in ["config", "data", "log"] {
        ok(&t.call(&["mail", "mkdir", target]));
    }
    let data = t.p(STALWART_DATA_DIR);
    let config = t.p(STALWART_CONFIG_DIR);
    let log = t.p(STALWART_LOG_DIR);
    std::fs::create_dir_all(data.join("data")).unwrap();
    std::fs::create_dir_all(data.join("certs")).unwrap();
    std::fs::write(data.join("data/000001.sst"), b"sst").unwrap();
    std::fs::write(data.join("data/CURRENT"), b"MANIFEST-000001\n").unwrap();
    std::fs::write(data.join("certs/host.key"), b"key").unwrap();
    std::fs::write(config.join("config.json"), b"{}").unwrap();
    std::fs::write(log.join("stalwart.log"), b"log").unwrap();
    std::fs::create_dir_all(t.p("/srv")).unwrap();
    std::fs::write(t.p("/srv/outside"), b"not stalwart's").unwrap();
    set_mode(&t.p("/srv/outside"), 0o644);
    symlink(t.p("/srv/outside"), data.join("data/link")).unwrap();

    set_mode(&data, 0o775);
    set_mode(&data.join("data"), 0o755);
    set_mode(&data.join("certs"), 0o775);
    set_mode(&data.join("data/000001.sst"), 0o644);
    set_mode(&data.join("data/CURRENT"), 0o664);
    set_mode(&data.join("certs/host.key"), 0o600);
    set_mode(&config, 0o775);
    set_mode(&config.join("config.json"), 0o664);
    set_mode(&log, 0o755);
    set_mode(&log.join("stalwart.log"), 0o644);

    let v = json_of(&t.call(&["mail", "tighten", "data"]));
    assert_eq!(v["changed"], 5, "{v}");
    assert_eq!(v["skippedLinks"], 1, "{v}");
    assert_eq!(v["skippedHardLinks"], 0, "{v}");
    let v = json_of(&t.call(&["mail", "tighten", "config"]));
    assert_eq!(v["changed"], 2, "{v}");
    let v = json_of(&t.call(&["mail", "tighten", "log"]));
    assert_eq!(v["changed"], 2, "{v}");

    let want = [
        (data.clone(), 0o750),
        (data.join("data"), 0o750),
        (data.join("certs"), 0o750),
        (data.join("data/000001.sst"), 0o640),
        (data.join("data/CURRENT"), 0o640),
        (data.join("certs/host.key"), 0o600),
        (config.clone(), 0o750),
        (config.join("config.json"), 0o640),
        (log.clone(), 0o750),
        (log.join("stalwart.log"), 0o640),
    ];
    for (p, m) in &want {
        assert_eq!(mode_of(p), *m, "{p:?}");
    }
    // The link was not followed.
    assert_eq!(mode_of(&t.p("/srv/outside")), 0o644);

    // Idempotent: nothing left to change.
    for target in ["config", "data", "log"] {
        let v = json_of(&t.call(&["mail", "tighten", target]));
        assert_eq!(v["changed"], 0, "{target}: {v}");
    }
    for (p, m) in &want {
        assert_eq!(mode_of(p), *m, "{p:?}");
    }

    // A missing target is nothing to tighten; a link AT the target refuses.
    ok(&t.call(&["mail", "remove", "log"]));
    let v = json_of(&t.call(&["mail", "tighten", "log"]));
    assert_eq!(v["missing"], true, "{v}");
    std::fs::create_dir_all(t.p("/srv/elsewhere")).unwrap();
    symlink(t.p("/srv/elsewhere"), &log).unwrap();
    assert_eq!(t.call(&["mail", "tighten", "log"]).code, exit::STATE);
    // Off-catalog targets never reach the walk.
    assert_eq!(t.call(&["mail", "tighten", "dropin-dir"]).code, exit::ARGV);
    assert_eq!(t.call(&["mail", "tighten", "/etc"]).code, exit::ARGV);
}

/// Protocol 17: `mail store-state` answers, as root, what the daemon user
/// can no longer see inside the 0750 tree.
#[test]
fn store_state_reports_config_json_and_the_store() {
    let t = box_root();
    let v = json_of(&t.call(&["mail", "store-state"]));
    assert_eq!((v["configJson"].clone(), v["dataStore"].clone()), (false.into(), false.into()), "{v}");
    for target in ["config", "data"] {
        ok(&t.call(&["mail", "mkdir", target]));
    }
    let v = json_of(&t.call(&["mail", "store-state"]));
    assert_eq!((v["configJson"].clone(), v["dataStore"].clone()), (false.into(), false.into()), "{v}");
    std::fs::write(t.p(STALWART_CONFIG), b"{}").unwrap();
    std::fs::create_dir_all(t.p(STALWART_DATA_STORE)).unwrap();
    let v = json_of(&t.call(&["mail", "store-state"]));
    assert_eq!((v["configJson"].clone(), v["dataStore"].clone()), (true.into(), true.into()), "{v}");
    // The daemon gates both verbs on this.
    let v = json_of(&t.call(&["helper", "version"]));
    assert_eq!(v["namespaces"]["mailmodes"], true, "{v}");
    assert_eq!(v["protocol"], k2_root_proto::version::PROTOCOL);
    assert!(v["protocol"].as_u64().expect("number") >= u64::from(k2_root_proto::version::MAIL_MODES_MIN_PROTOCOL));
}

#[test]
fn systemctl_vectors_are_fixed() {
    let t = box_root();
    for (w, want) in [
        ("daemon-reload", vec!["daemon-reload"]),
        ("enable-now", vec!["enable", "--now", "stalwart"]),
        ("restart", vec!["restart", "stalwart"]),
        ("stop", vec!["stop", "stalwart"]),
        ("disable-now", vec!["disable", "--now", "stalwart"]),
    ] {
        ok(&t.call(&["mail", "systemctl", w]));
        let last = t
            .calls()
            .into_iter()
            .rfind(|(p, a, _)| p == SYSTEMCTL && !a.iter().any(|x| x == "MainPID"))
            .unwrap();
        assert_eq!(last.1, want);
        assert!(last.2.is_none(), "no stdin to systemctl");
    }
}

#[test]
fn install_bin_accepts_only_pinned_tarballs() {
    let t = box_root();
    let o = t.call_in(&["mail", "install-bin"], b"not the pinned tarball");
    assert_eq!(o.code, exit::ARGV);
    assert!(o.stderr.contains("sha256 mismatch"));
    assert!(!t.p(STALWART_BIN).exists());
    // The two-entry check itself, with a table we control.
    let tarball = b"pretend tarball";
    use sha2::Digest;
    let sha: String = sha2::Sha256::digest(tarball)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let sha: &'static str = Box::leak(sha.into_boxed_str());
    let pin = k2_root_proto::stalwart::StalwartArtifact {
        arch: "x86_64",
        triple: "t",
        sha256: sha,
    };
    let other = k2_root_proto::stalwart::StalwartArtifact {
        arch: "x86_64",
        triple: "t",
        sha256: "0".repeat(64).leak(),
    };
    assert_eq!(
        crate::mail::match_archive(tarball, &pin, &[("0.0.1", &other)]).unwrap(),
        k2_root_proto::stalwart::STALWART_PINNED_VERSION
    );
    // Every upgrade source is accepted, not only the first (0.16.25 moves
    // from 0.16.20 OR 0.16.10; the rollback reinstalls whichever it was).
    assert_eq!(
        crate::mail::match_archive(tarball, &other, &[("0.0.2", &other), ("0.0.1", &pin)]).unwrap(),
        "0.0.1"
    );
    assert!(crate::mail::match_archive(tarball, &other, &[("0.0.1", &other)]).is_err());
    assert!(crate::mail::match_archive(tarball, &other, &[]).is_err());
}

#[test]
fn install_bin_sources_are_the_proto_upgrade_table() {
    use k2_root_proto::stalwart::{
        upgrade_from_artifact, STALWART_OLDER_VERSION, STALWART_PREVIOUS_VERSION,
        STALWART_UPGRADE_FROM,
    };
    for arch in ["x86_64", "aarch64"] {
        let got = crate::mail::upgrade_sources_for_arch(arch).unwrap();
        assert_eq!(got.len(), STALWART_UPGRADE_FROM.len());
        let versions: Vec<&str> = got.iter().map(|(v, _)| *v).collect();
        assert_eq!(
            versions,
            vec![STALWART_PREVIOUS_VERSION, STALWART_OLDER_VERSION]
        );
        for (v, a) in &got {
            assert_eq!(a.sha256, upgrade_from_artifact(v, arch).unwrap().sha256);
        }
    }
    assert!(crate::mail::upgrade_sources_for_arch("riscv64").is_err());
}

#[test]
fn extract_member_is_exact_stalwart_file() {
    fn pack(files: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (name, data, kind) in files {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            if *kind == tar::EntryType::Symlink {
                h.set_link_name("/etc/shadow").unwrap();
                h.set_size(0);
            }
            h.set_path(name).unwrap();
            h.set_cksum();
            b.append(&h, &data[..]).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }
    let good = pack(&[
        ("README", b"x", tar::EntryType::Regular),
        ("stalwart", b"\x7fELFbin", tar::EntryType::Regular),
    ]);
    assert_eq!(
        crate::mail::extract_stalwart_member(&good).unwrap(),
        b"\x7fELFbin"
    );
    for bad in [
        pack(&[("x/stalwart", b"bin", tar::EntryType::Regular)]),
        pack(&[("stalwart", b"", tar::EntryType::Symlink)]),
        pack(&[("stalwart", b"", tar::EntryType::Regular)]),
        pack(&[("other", b"bin", tar::EntryType::Regular)]),
    ] {
        assert!(crate::mail::extract_stalwart_member(&bad).is_err());
    }
}

#[test]
fn usage_reports_layout_under_the_root() {
    let t = box_root();
    std::fs::create_dir_all(t.p("/var/lib/stalwart/data")).unwrap();
    std::fs::write(t.p("/var/lib/stalwart/data/a.sst"), vec![0u8; 100]).unwrap();
    let o = t.call(&["mail", "usage"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["dataBytes"], 100);
}

// ── pg ──────────────────────────────────────────────────────────────────

#[test]
fn psql_runs_through_runuser_with_an_argv_array() {
    let t = box_root();
    t.exec.0.borrow_mut().answers.insert(
        RUNUSER.into(),
        ExecOut {
            status: 0,
            stdout: b"1\n".to_vec(),
            stderr: vec![],
        },
    );
    let o = t.call_in(
        &[
            "pg",
            "psql",
            "-d",
            "myapp_test",
            "-v",
            "ON_ERROR_STOP=1",
            "-tA",
        ],
        b"SELECT 1;",
    );
    ok(&o);
    assert_eq!(o.stdout, b"1\n");
    let (prog, args, stdin) = t
        .calls()
        .into_iter()
        .find(|(p, _, _)| p == RUNUSER)
        .unwrap();
    assert_eq!(prog, "/usr/sbin/runuser");
    assert_eq!(
        args,
        vec![
            "-u",
            "postgres",
            "--",
            "/usr/bin/env",
            "PGOPTIONS=-c search_path=pg_catalog,pg_temp -c role=none -c standard_conforming_strings=on -c client_encoding=UTF8",
            "PGCLIENTENCODING=UTF8",
            "/usr/bin/psql",
            "-X",
            "-d",
            "myapp_test",
            "-v",
            "ON_ERROR_STOP=1",
            "-tA"
        ]
    );
    assert_eq!(stdin.as_deref(), Some(&b"SELECT 1;"[..]));
    assert!(t
        .calls()
        .iter()
        .all(|(p, _, _)| p != "/bin/sh" && p != "/usr/bin/su"));
    // The SQL never reaches the audit line.
    assert!(t.audit.0.borrow().iter().all(|l| !l.contains("SELECT")));
}

#[test]
fn psql_failure_relays_postgres_words() {
    let t = box_root();
    t.exec.0.borrow_mut().answers.insert(
        RUNUSER.into(),
        ExecOut {
            status: 3,
            stdout: vec![],
            stderr: b"ERROR:  role \"x\" already exists".to_vec(),
        },
    );
    let o = t.call_in(&["pg", "psql", "-d", "postgres"], b"CREATE ROLE x;");
    assert_eq!(o.code, exit::IO);
    assert!(o.stderr.contains("already exists"));
}

#[test]
fn pg_systemctl_vectors() {
    let t = box_root();
    ok(&t.call(&["pg", "systemctl", "enable", "--now", "postgresql"]));
    ok(&t.call(&["pg", "systemctl", "restart", "postgresql@16-main"]));
    ok(&t.call(&["pg", "systemctl", "daemon-reload"]));
    let calls: Vec<Vec<String>> = t
        .calls()
        .into_iter()
        .filter(|(p, a, _)| p == SYSTEMCTL && !a.iter().any(|x| x == "MainPID"))
        .map(|(_, a, _)| a)
        .collect();
    assert_eq!(
        calls,
        vec![
            vec!["enable".to_string(), "--now".into(), "postgresql".into()],
            vec!["restart".to_string(), "postgresql@16-main".into()],
            vec!["daemon-reload".to_string()],
        ]
    );
}

fn pg_cluster(t: &T, ver: &str) {
    std::fs::create_dir_all(t.p(&format!("/etc/postgresql/{ver}/main/conf.d"))).unwrap();
}

#[test]
fn ram_fence_writes_canned_files() {
    let t = box_root();
    pg_cluster(&t, "16");
    pg_cluster(&t, "15");
    let o = t.call(&["pg", "install-ram-fence"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["clusters"], serde_json::json!(["15", "16"]));
    for p in [PG_RAM_DROPIN_PATH, PG_RAM_TEMPLATE_DROPIN_PATH] {
        assert_eq!(
            std::fs::read_to_string(t.p(p)).unwrap(),
            k2_root_proto::templates::pg_ram_dropin()
        );
    }
    for ver in ["15", "16"] {
        let f = t.p(&format!("/etc/postgresql/{ver}/main/conf.d/99-k2-ram.conf"));
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            k2_root_proto::templates::pg_guc_conf()
        );
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }
    // No /etc/postgresql at all: drop-ins only.
    let t = box_root();
    let o = t.call(&["pg", "install-ram-fence"]);
    ok(&o);
}

#[test]
fn ram_fence_refuses_planted_links_and_writes_nothing() {
    // RH9: a conf.d that is a symlink (postgres can plant one).
    let t = box_root();
    std::fs::create_dir_all(t.p("/etc/postgresql/16/main")).unwrap();
    symlink(t.p("/etc/sudoers.d"), t.p("/etc/postgresql/16/main/conf.d")).unwrap();
    assert_eq!(t.call(&["pg", "install-ram-fence"]).code, exit::STATE);
    assert!(!t.p(PG_RAM_DROPIN_PATH).exists(), "nothing written");
    assert!(std::fs::read_dir(t.p("/etc/sudoers.d"))
        .unwrap()
        .next()
        .is_none());

    // A 99-k2-ram.conf that is a symlink.
    let t = box_root();
    pg_cluster(&t, "16");
    symlink(
        t.p("/etc/sudoers.d/x"),
        t.p("/etc/postgresql/16/main/conf.d/99-k2-ram.conf"),
    )
    .unwrap();
    assert_eq!(t.call(&["pg", "install-ram-fence"]).code, exit::STATE);
    assert!(!t.p(PG_RAM_DROPIN_PATH).exists(), "nothing written");
    assert!(!t.p("/etc/sudoers.d/x").exists());

    // A link higher up (main).
    let t = box_root();
    std::fs::create_dir_all(t.p("/etc/postgresql/16")).unwrap();
    std::fs::create_dir_all(t.p("/srv/fake/conf.d")).unwrap();
    symlink(t.p("/srv/fake"), t.p("/etc/postgresql/16/main")).unwrap();
    assert_eq!(t.call(&["pg", "install-ram-fence"]).code, exit::STATE);
    assert!(!t.p("/srv/fake/conf.d/99-k2-ram.conf").exists());
}

// ── keep ────────────────────────────────────────────────────────────────

#[test]
fn keep_lifecycle_modes_and_refusals() {
    let t = box_root();
    let st = |t: &T| -> serde_json::Value {
        serde_json::from_slice(&t.call(&["keep", "status"]).stdout).unwrap()
    };
    assert_eq!(st(&t)["kek"], "absent");
    // get before init: refused.
    assert_eq!(t.call(&["keep", "kek", "get"]).code, exit::STATE);
    let o = t.call(&["keep", "kek", "init"]);
    ok(&o);
    assert!(o.stdout.is_empty(), "init prints nothing");
    assert_eq!(
        t.call(&["keep", "kek", "init"]).code,
        exit::STATE,
        "refuses when present"
    );
    let k1 = t.call(&["keep", "kek", "get"]);
    ok(&k1);
    assert_eq!(k1.stdout.len(), 32);
    let store = t.p("/var/lib/k2-root-helper/keep/k2");
    assert_eq!(
        std::fs::metadata(&store).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(store.join("kek"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(t.p(KEEP_DIR))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    // stage → abort leaves kek alone.
    let s = t.call(&["keep", "kek", "stage"]);
    ok(&s);
    assert_eq!(st(&t)["next"], "present");
    ok(&t.call(&["keep", "kek", "abort"]));
    assert_eq!(st(&t)["next"], "absent");
    assert_eq!(t.call(&["keep", "kek", "get"]).stdout, k1.stdout);
    assert_eq!(
        t.call(&["keep", "kek", "commit"]).code,
        exit::STATE,
        "nothing staged"
    );

    // stage → commit swaps.
    let s = t.call(&["keep", "kek", "stage"]);
    ok(&t.call(&["keep", "kek", "commit"]));
    assert_eq!(t.call(&["keep", "kek", "get"]).stdout, s.stdout);
    assert_eq!(std::fs::read(store.join("kek.prev")).unwrap(), k1.stdout);

    // gen.
    let g = |o: crate::Outcome| -> u64 {
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()["gen"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(g(t.call(&["keep", "gen", "get"])), 0);
    assert_eq!(g(t.call(&["keep", "gen", "bump"])), 1);
    assert_eq!(g(t.call(&["keep", "gen", "bump"])), 2);
    assert_eq!(st(&t)["gen"], 2);

    // The KEK never reaches the audit line.
    let hex: String = k1.stdout.iter().map(|b| format!("{b:02x}")).collect();
    assert!(t.audit.0.borrow().iter().all(|l| !l.contains(&hex)));
}

/// 0.46.20: a commit stopped at any point leaves exactly one `kek` that
/// is the old key or the new one, never none.
#[test]
fn keep_commit_stopped_between_its_steps_keeps_a_kek() {
    let t = box_root();
    let store = t.p("/var/lib/k2-root-helper/keep/k2");
    ok(&t.call(&["keep", "kek", "init"]));
    let old = t.call(&["keep", "kek", "get"]).stdout;
    let staged = t.call(&["keep", "kek", "stage"]).stdout;

    // Stop after the copy to kek.prev, before the rename: old key in place.
    crate::keep::COMMIT_STOP.with(|c| c.set(Some("prev-written")));
    assert_ne!(t.call(&["keep", "kek", "commit"]).code, exit::OK);
    crate::keep::COMMIT_STOP.with(|c| c.set(None));
    assert_eq!(std::fs::read(store.join("kek")).unwrap(), old, "kek untouched on disk");
    assert_eq!(std::fs::read(store.join("kek.next")).unwrap(), staged, "still staged");
    assert_eq!(t.call(&["keep", "kek", "get"]).stdout, old);

    // Commit again; stop right after the rename: new key in place.
    crate::keep::COMMIT_STOP.with(|c| c.set(Some("renamed")));
    assert_ne!(t.call(&["keep", "kek", "commit"]).code, exit::OK);
    crate::keep::COMMIT_STOP.with(|c| c.set(None));
    assert_eq!(std::fs::read(store.join("kek")).unwrap(), staged);
    assert!(!store.join("kek.next").exists());
    assert_eq!(std::fs::read(store.join("kek.prev")).unwrap(), old);
    assert_eq!(t.call(&["keep", "kek", "get"]).stdout, staged);
}

/// 0.46.20: `kek.prev` (the key a commit replaced) stays while a change is
/// staged and goes with `kek abort` once nothing is staged (the daemon's
/// retire step).
#[test]
fn keep_abort_with_nothing_staged_retires_kek_prev() {
    let t = box_root();
    let store = t.p("/var/lib/k2-root-helper/keep/k2");
    ok(&t.call(&["keep", "kek", "init"]));
    let k1 = t.call(&["keep", "kek", "get"]).stdout;
    let s1 = t.call(&["keep", "kek", "stage"]).stdout;
    ok(&t.call(&["keep", "kek", "commit"]));
    assert_eq!(std::fs::read(store.join("kek.prev")).unwrap(), k1);
    // Staged again: kek.prev is left alone.
    let s2 = t.call(&["keep", "kek", "stage"]).stdout;
    assert_eq!(std::fs::read(store.join("kek.prev")).unwrap(), k1, "kept while a change is staged");
    ok(&t.call(&["keep", "kek", "commit"]));
    assert_eq!(std::fs::read(store.join("kek.prev")).unwrap(), s1);
    // Nothing staged: abort retires it; kek stays.
    ok(&t.call(&["keep", "kek", "abort"]));
    assert!(!store.join("kek.prev").exists(), "retired");
    assert_eq!(t.call(&["keep", "kek", "get"]).stdout, s2);
    ok(&t.call(&["keep", "kek", "abort"]));
    assert_eq!(t.call(&["keep", "kek", "get"]).stdout, s2, "a second abort changes nothing");
}

/// A store an earlier helper left between its two commit renames (kek.prev
/// and kek.next, no kek) is settled by the next keep verb: kek.next becomes
/// kek, and nothing (init, abort) can replace or drop it.
#[test]
fn keep_settles_a_commit_an_earlier_helper_left_halfway() {
    let t = box_root();
    let store = t.p("/var/lib/k2-root-helper/keep/k2");
    let half = |t: &T| -> (Vec<u8>, Vec<u8>) {
        ok(&t.call(&["keep", "kek", "init"]));
        let old = t.call(&["keep", "kek", "get"]).stdout;
        let staged = t.call(&["keep", "kek", "stage"]).stdout;
        // The old commit's first rename, then the stop.
        std::fs::rename(store.join("kek"), store.join("kek.prev")).unwrap();
        (old, staged)
    };
    let (old, staged) = half(&t);
    let st: serde_json::Value = serde_json::from_slice(&t.call(&["keep", "status"]).stdout).unwrap();
    assert_eq!((st["kek"].as_str(), st["next"].as_str()), (Some("present"), Some("absent")));
    assert_eq!(t.call(&["keep", "kek", "get"]).stdout, staged);
    assert_eq!(std::fs::read(store.join("kek.prev")).unwrap(), old);

    // Abort and init on the half state keep the staged key too.
    for verb in [["keep", "kek", "abort"], ["keep", "kek", "init"]] {
        let t = box_root();
        let store = t.p("/var/lib/k2-root-helper/keep/k2");
        ok(&t.call(&["keep", "kek", "init"]));
        let staged = t.call(&["keep", "kek", "stage"]).stdout;
        std::fs::rename(store.join("kek"), store.join("kek.prev")).unwrap();
        let _ = t.call(&verb);
        assert_eq!(std::fs::read(store.join("kek")).unwrap(), staged, "{verb:?}");
        assert!(!store.join("kek.next").exists(), "{verb:?}");
    }
}

#[test]
fn keep_store_is_keyed_by_the_caller_walk_user() {
    let t = box_root();
    // Two daemons on one box: k2 and k2std.
    let toml = "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n\
                [[daemon]]\nuser = \"k2std\"\nunit = \"k2-daemon-std.service\"\nscope = \"system\"\n";
    std::fs::write(t.p(DAEMON_TOML), toml).unwrap();
    ok(&t.call(&["keep", "kek", "init"]));
    {
        let mut p = t.procs.0.borrow_mut();
        p.users.insert("k2std".into(), 1002);
        p.procs.insert(
            7000,
            P {
                exe: "/home/k2std/.local/bin/k2-daemon".into(),
                exe_owner: 1002,
                ppid: 1,
                ruid: 1002,
                sid: 7000,
            },
        );
        let sudo = p.procs.get_mut(&SUDO_PID).unwrap();
        sudo.ppid = 7000;
        sudo.sid = 7000;
    }
    t.exec
        .0
        .borrow_mut()
        .main_pids
        .insert("k2-daemon-std.service".into(), 7000);
    let st: serde_json::Value =
        serde_json::from_slice(&t.call(&["keep", "status"]).stdout).unwrap();
    assert_eq!(st["kek"], "absent", "k2std sees its own (empty) store");
    ok(&t.call(&["keep", "kek", "init"]));
    assert!(t.p("/var/lib/k2-root-helper/keep/k2/kek").exists());
    assert!(t.p("/var/lib/k2-root-helper/keep/k2std/kek").exists());
}

#[test]
fn keep_refuses_a_linked_store() {
    let t = box_root();
    std::fs::create_dir_all(t.p("/var/lib/k2-root-helper/keep")).unwrap();
    std::fs::create_dir_all(t.p("/tmp/attacker")).unwrap();
    symlink(t.p("/tmp/attacker"), t.p("/var/lib/k2-root-helper/keep/k2")).unwrap();
    assert_eq!(t.call(&["keep", "kek", "init"]).code, exit::STATE);
    assert!(std::fs::read_dir(t.p("/tmp/attacker"))
        .unwrap()
        .next()
        .is_none());
}

// ── self-update / rollback (§9.2, §9.3) ─────────────────────────────────

fn build(version: &str, protocol: u32) -> Vec<u8> {
    fake_elf("x86_64", &format_marker(version, protocol, "x86_64"))
}

fn payload(elf: &[u8], version: &str, protocol: u32) -> Vec<u8> {
    let sig = sign_with_test_key(elf, &trusted_comment("x86_64", version, protocol));
    encode_payload(&sig, elf)
}

fn next_version() -> String {
    let v = crate::core::running_version();
    format!("{}.{}.{}", v.0, v.1, v.2 + 1)
}

#[test]
fn self_update_installs_a_signed_newer_build_and_keeps_prev() {
    let t = box_root();
    let old = std::fs::read(t.p(HELPER_PATH)).unwrap();
    let nv = next_version();
    let elf = build(&nv, PROTOCOL);
    let o = t.call_in(&["helper", "self-update"], &payload(&elf, &nv, PROTOCOL));
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["result"], "updated");
    assert_eq!(v["to"], nv);
    assert_eq!(std::fs::read(t.p(HELPER_PATH)).unwrap(), elf);
    assert_eq!(
        std::fs::read(t.p("/usr/local/libexec/k2-root-helper.prev")).unwrap(),
        old,
        ".prev byte for byte"
    );
    assert_eq!(
        std::fs::metadata(t.p(HELPER_PATH))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    assert!(!t.p("/usr/local/libexec/.k2-root-helper.new").exists());
    // Never executed: no child process at all during self-update.
    assert!(t.non_query_calls().is_empty());
    let audit = t.audit.0.borrow();
    let line = audit.last().unwrap();
    assert!(
        line.contains(&nv) && line.contains("keyId") && line.contains("sha256"),
        "{line}"
    );
}

#[test]
fn self_update_refusals_change_nothing() {
    let nv = next_version();
    let good = build(&nv, PROTOCOL);
    let cur = crate::core::VERSION.to_string();
    let older = {
        let v = crate::core::running_version();
        format!("{}.{}.{}", v.0, v.1.saturating_sub(1), 0)
    };
    type Payload = Box<dyn Fn(&T) -> Vec<u8>>;
    let cases: Vec<(&str, Payload)> = vec![
        (
            "bad signature",
            Box::new(|_t: &T| {
                let mut p = payload(&build(&next_version(), PROTOCOL), &next_version(), PROTOCOL);
                let n = p.len();
                p[n - 70] ^= 0xff;
                p
            }),
        ),
        (
            "tampered comment",
            Box::new(|_t: &T| {
                let nv = next_version();
                let elf = build(&nv, PROTOCOL);
                let sig = sign_with_test_key(&elf, &trusted_comment("x86_64", &nv, PROTOCOL));
                let forged = sig.replace(
                    &format!("protocol:{PROTOCOL}"),
                    &format!("protocol:{}", PROTOCOL + 1),
                );
                encode_payload(&forged, &elf)
            }),
        ),
        (
            "daemon asset",
            Box::new(|_t: &T| {
                let nv = next_version();
                let elf = build(&nv, PROTOCOL);
                let sig = sign_with_test_key(
                    &elf,
                    &format!("file:k2-daemon-linux-x86_64 version:{nv} protocol:{PROTOCOL}"),
                );
                encode_payload(&sig, &elf)
            }),
        ),
        (
            "wrong arch",
            Box::new(|_t: &T| {
                let nv = next_version();
                let elf = fake_elf("aarch64", &format_marker(&nv, PROTOCOL, "aarch64"));
                let sig = sign_with_test_key(&elf, &trusted_comment("aarch64", &nv, PROTOCOL));
                encode_payload(&sig, &elf)
            }),
        ),
        (
            "zero markers",
            Box::new(|_t: &T| {
                let nv = next_version();
                let elf = fake_elf("x86_64", "none");
                payload(&elf, &nv, PROTOCOL)
            }),
        ),
        (
            "two markers",
            Box::new(|_t: &T| {
                let nv = next_version();
                let mut elf = build(&nv, PROTOCOL);
                elf.extend_from_slice(format_marker(&nv, PROTOCOL, "x86_64").as_bytes());
                payload(&elf, &nv, PROTOCOL)
            }),
        ),
        (
            "marker mismatch",
            Box::new(|_t: &T| {
                let nv = next_version();
                let elf = build("99.0.0", PROTOCOL);
                payload(&elf, &nv, PROTOCOL)
            }),
        ),
        (
            "lower version",
            Box::new(move |_t: &T| payload(&build(&older, PROTOCOL), &older, PROTOCOL)),
        ),
        (
            "lower protocol",
            Box::new(|_t: &T| {
                let nv = next_version();
                payload(&build(&nv, 3), &nv, 3)
            }),
        ),
        (
            "oversize",
            Box::new(|_t: &T| vec![0u8; k2_root_proto::verbs::CAP_SELF_UPDATE + 1]),
        ),
        (
            "stage symlink",
            Box::new(|t: &T| {
                symlink(
                    t.p("/etc/victim"),
                    t.p("/usr/local/libexec/.k2-root-helper.new"),
                )
                .unwrap();
                payload(&build(&next_version(), PROTOCOL), &next_version(), PROTOCOL)
            }),
        ),
        (
            "group-writable parent",
            Box::new(|t: &T| {
                std::fs::set_permissions(
                    t.p("/usr/local/libexec"),
                    std::fs::Permissions::from_mode(0o775),
                )
                .unwrap();
                payload(&build(&next_version(), PROTOCOL), &next_version(), PROTOCOL)
            }),
        ),
        (
            "non-canonical exe",
            Box::new(|_t: &T| {
                payload(&build(&next_version(), PROTOCOL), &next_version(), PROTOCOL)
            }),
        ),
        (
            "refused version",
            Box::new(|t: &T| {
                std::fs::create_dir_all(t.p(STATE_DIR)).unwrap();
                std::fs::write(
                    t.p(STATE_JSON),
                    format!("{{\"refused\":[\"{}\"]}}", next_version()),
                )
                .unwrap();
                payload(&build(&next_version(), PROTOCOL), &next_version(), PROTOCOL)
            }),
        ),
    ];
    for (name, make) in cases {
        let mut t = box_root();
        if name == "non-canonical exe" {
            t.ctx.self_exe = t.p("/usr/lib/k2/k2-root-helper");
        }
        std::fs::write(t.p("/etc/victim"), b"keep").unwrap();
        let before = std::fs::read(t.p(HELPER_PATH)).unwrap();
        let input = make(&t);
        let o = t.call_in(&["helper", "self-update"], &input);
        assert_ne!(o.code, exit::OK, "{name}: should refuse");
        assert!(
            o.code == exit::SIGNATURE || o.code == exit::ARGV || o.code == exit::STATE,
            "{name}: code {}",
            o.code
        );
        assert_eq!(
            std::fs::read(t.p(HELPER_PATH)).unwrap(),
            before,
            "{name}: helper unchanged"
        );
        assert!(
            !t.p("/usr/local/libexec/k2-root-helper.prev").exists(),
            "{name}: no prev"
        );
        assert_eq!(
            std::fs::read(t.p("/etc/victim")).unwrap(),
            b"keep",
            "{name}"
        );
    }
    // Same version: a no-op success.
    let t = box_root();
    let o = t.call_in(
        &["helper", "self-update"],
        &payload(&build(&cur, PROTOCOL), &cur, PROTOCOL),
    );
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stdout).contains("\"same\""));
    let _ = good;
}

#[test]
fn self_update_without_test_keys_trusts_nothing_until_the_ceremony() {
    let mut t = box_root();
    t.ctx.test_keys = false;
    let nv = next_version();
    let o = t.call_in(
        &["helper", "self-update"],
        &payload(&build(&nv, PROTOCOL), &nv, PROTOCOL),
    );
    assert_eq!(o.code, exit::SIGNATURE);
}

#[test]
fn self_rollback_restores_prev_and_refuses_the_bad_version_afterwards() {
    let t = box_root();
    // No .prev: refused.
    assert_eq!(t.call(&["helper", "self-rollback"]).code, exit::STATE);
    let old = std::fs::read(t.p(HELPER_PATH)).unwrap();
    let nv = next_version();
    ok(&t.call_in(
        &["helper", "self-update"],
        &payload(&build(&nv, PROTOCOL), &nv, PROTOCOL),
    ));
    // Rollback runs from the (new) current binary; in the test ctx our own
    // version is VERSION, which is what goes on the refuse list.
    let o = t.call(&["helper", "self-rollback"]);
    ok(&o);
    assert_eq!(std::fs::read(t.p(HELPER_PATH)).unwrap(), old);
    assert!(t.p("/usr/local/libexec/k2-root-helper.bad").exists());
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(t.p(STATE_JSON)).unwrap()).unwrap();
    assert!(state["refused"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == crate::core::VERSION));
    // And an agent cannot roll back.
    let t2 = box_root();
    t2.as_agent();
    assert_eq!(t2.call(&["helper", "self-rollback"]).code, exit::NOT_DAEMON);
}

#[test]
fn rollback_refuse_list_blocks_reinstall() {
    let t = box_root();
    std::fs::create_dir_all(t.p(STATE_DIR)).unwrap();
    let nv = next_version();
    std::fs::write(t.p(STATE_JSON), format!("{{\"refused\":[\"{nv}\"]}}")).unwrap();
    let o = t.call_in(
        &["helper", "self-update"],
        &payload(&build(&nv, PROTOCOL), &nv, PROTOCOL),
    );
    assert_eq!(o.code, exit::SIGNATURE);
    assert!(o.stderr.contains("rolled back"));
}

// ── legacy retire, audit, lock ──────────────────────────────────────────

#[test]
fn legacy_retire_removes_only_the_fixed_files_then_checks_sudoers() {
    let t = box_root();
    for p in [
        LEGACY_PG_HELPER,
        LEGACY_PG_SUDOERS,
        LEGACY_MAIL_HELPER,
        LEGACY_MAIL_SUDOERS,
    ] {
        std::fs::write(t.p(p), b"x").unwrap();
    }
    let o = t.call(&["helper", "legacy-retire", "pg"]);
    ok(&o);
    assert!(!t.p(LEGACY_PG_HELPER).exists() && !t.p(LEGACY_PG_SUDOERS).exists());
    assert!(
        t.p(LEGACY_MAIL_HELPER).exists(),
        "mail helper kept one train"
    );
    assert!(t
        .calls()
        .iter()
        .any(|(p, a, _)| p == VISUDO && a == &vec!["-c".to_string(), "-q".to_string()]));
    // A symlink planted at a legacy path is refused, not followed.
    std::fs::remove_file(t.p(LEGACY_MAIL_SUDOERS)).unwrap();
    symlink(t.p("/etc/victim"), t.p(LEGACY_MAIL_SUDOERS)).unwrap();
    std::fs::write(t.p("/etc/victim"), b"keep").unwrap();
    assert_eq!(
        t.call(&["helper", "legacy-retire", "mail"]).code,
        exit::STATE
    );
    assert!(t.p("/etc/victim").exists());
}

#[test]
fn lock_serializes_mutating_verbs() {
    let t = box_root();
    let held = crate::take_lock(&t.ctx, "mail").expect("first lock");
    let o = t.call(&["mail", "systemctl", "restart"]);
    assert_eq!(o.code, exit::STATE);
    assert!(o.stderr.contains("busy"));
    // Read verbs take no lock; other namespaces have their own lock.
    ok(&t.call(&["mail", "usage"]));
    ok(&t.call(&["pg", "systemctl", "daemon-reload"]));
    ok(&t.call(&["keep", "gen", "bump"]));
    // A held lock is taken BEFORE stdin is read: an install-bin waiting
    // on the lock never buffers its tarball.
    let o = crate::run(&t.ctx, &["mail", "install-bin"], NoRead);
    assert_eq!(o.code, exit::STATE);
    drop(held);
    ok(&t.call(&["mail", "systemctl", "restart"]));
}

// ── helper cli-refresh (protocol 9) ──────────────────────────────────────

fn cli_json(o: &crate::Outcome) -> serde_json::Value {
    ok(o);
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn cli_refresh_replaces_only_an_older_k2_cli_and_is_idempotent() {
    use crate::core::{cli_text, cli_version_of};
    let t = box_root();
    let to = cli_version_of(cli_text().as_bytes()).expect("embedded CLI has a version");
    std::fs::create_dir_all(t.p(CLI_DIR)).unwrap();
    let cli = t.p(CLI_PATH);

    // Absent: nothing created (a box may get its CLI from a package).
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!((v["result"].as_str(), v["reason"].as_str()), (Some("skipped"), Some("absent")));
    assert!(!cli.exists());

    // A stale K2 CLI (a fleet box had 0.40.148) is replaced with the helper's copy, 0755.
    std::fs::write(&cli, "#!/bin/bash\nK2_CLI_VERSION=\"0.40.148\"\necho old\n").unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!(v["result"], "updated", "{v}");
    assert_eq!(v["from"], "0.40.148");
    assert_eq!(v["to"].as_str(), Some(to.as_str()));
    assert_eq!(std::fs::read_to_string(&cli).unwrap(), cli_text());
    assert_eq!(std::fs::metadata(&cli).unwrap().permissions().mode() & 0o7777, 0o755);
    let line: serde_json::Value =
        serde_json::from_str(&t.audit.0.borrow().last().unwrap().clone()).unwrap();
    assert_eq!((line["verb"].as_str(), line["cli"].as_str()), (Some("helper cli-refresh"), Some("updated")));
    assert_eq!(line["from"], "0.40.148");

    // Second pass: unchanged, the file untouched.
    let before = std::fs::metadata(&cli).unwrap().modified().unwrap();
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!(v["result"], "unchanged", "{v}");
    assert_eq!(std::fs::metadata(&cli).unwrap().modified().unwrap(), before);

    // Never a downgrade: a newer CLI stays.
    let newer = "#!/bin/bash\nK2_CLI_VERSION=\"99.0.0\"\n";
    std::fs::write(&cli, newer).unwrap();
    assert_eq!(cli_json(&t.call(&["helper", "cli-refresh"]))["result"], "unchanged");
    assert_eq!(std::fs::read_to_string(&cli).unwrap(), newer);

    // Not the K2 CLI (no marker, or not bash): never replaced.
    for other in ["#!/bin/sh\nK2_CLI_VERSION=\"0.1.0\"\n", "#!/bin/bash\necho some other k2\n", "\x7fELF"] {
        std::fs::write(&cli, other).unwrap();
        let v = cli_json(&t.call(&["helper", "cli-refresh"]));
        assert_eq!((v["result"].as_str(), v["reason"].as_str()), (Some("skipped"), Some("not the CLI this helper installs")), "{other:?}");
        assert_eq!(std::fs::read_to_string(&cli).unwrap(), other);
    }

    // A symlink (the macOS app's, a dev's repo link) is never followed.
    std::fs::remove_file(&cli).unwrap();
    let victim = t.p("/etc/victim-cli");
    std::fs::write(&victim, "#!/bin/bash\nK2_CLI_VERSION=\"0.1.0\"\n").unwrap();
    symlink(&victim, &cli).unwrap();
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!((v["result"].as_str(), v["reason"].as_str()), (Some("skipped"), Some("symlink")));
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "#!/bin/bash\nK2_CLI_VERSION=\"0.1.0\"\n");
    assert!(std::fs::symlink_metadata(&cli).unwrap().file_type().is_symlink());

    // A directory at the path is not a file to replace.
    std::fs::remove_file(&cli).unwrap();
    std::fs::create_dir(&cli).unwrap();
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!(v["reason"], "not a regular file");
}

#[test]
fn cli_refresh_is_the_daemons_call_and_takes_no_argv_or_stdin() {
    let t = box_root();
    std::fs::create_dir_all(t.p(CLI_DIR)).unwrap();
    let stale = "#!/bin/bash\nK2_CLI_VERSION=\"0.40.148\"\n";
    std::fs::write(t.p(CLI_PATH), stale).unwrap();
    // Root's 0755 CLI, whatever the umask (a group-writable one is skipped).
    std::fs::set_permissions(t.p(CLI_PATH), std::fs::Permissions::from_mode(0o755)).unwrap();
    // An agent (a child of the daemon) may not ask root to write PATH.
    t.as_agent();
    assert_eq!(t.call(&["helper", "cli-refresh"]).code, exit::NOT_DAEMON);
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), stale);
    t.as_daemon();
    // No path, version or content from argv; stdin is never read.
    assert_eq!(t.call(&["helper", "cli-refresh", "/etc/passwd"]).code, exit::ARGV);
    let o = crate::run(&t.ctx, &["helper", "cli-refresh"], NoRead);
    assert_eq!(cli_json(&o)["result"], "updated");
    // `helper version` says the helper serves it, and which CLI it carries.
    let v = cli_json(&t.call(&["helper", "version"]));
    assert_eq!(v["namespaces"]["cli"], true);
    assert_eq!(
        v["cliVersion"].as_str(),
        crate::core::cli_version_of(crate::core::cli_text().as_bytes()).as_deref()
    );
}

const STALE_CLI: &str = "#!/bin/bash\nK2_CLI_VERSION=\"0.40.148\"\necho old\n";

/// A box with a stale root-installed CLI at the brand's `CLI_PATH`
/// (`/usr/local/bin/k2` in brand k2).
fn stale_box() -> T {
    let t = box_root();
    std::fs::write(t.p(CLI_PATH), STALE_CLI).unwrap();
    std::fs::set_permissions(t.p(CLI_PATH), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(t.p(CLI_DIR), std::fs::Permissions::from_mode(0o755)).unwrap();
    t
}

fn skipped_for(t: &T) -> String {
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!(v["result"], "skipped", "{v}");
    v["reason"].as_str().unwrap().to_string()
}

#[test]
fn cli_build_carries_the_product_version_and_its_hash() {
    use crate::core::{cli_text, cli_version_of, CLI_SHA256, VERSION};
    use sha2::Digest;
    // build.rs refuses a mismatch; this says so once more at test time.
    assert_eq!(cli_version_of(cli_text().as_bytes()).as_deref(), Some(VERSION));
    let sha: String = sha2::Sha256::digest(cli_text().as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(CLI_SHA256, Some(sha.as_str()));
    let v = cli_json(&box_root().call(&["helper", "version"]));
    assert_eq!(v["cliSha256"], sha);
    assert_eq!(v["cliVersion"], VERSION);
}

/// 0.46.18: the CLI rides compressed (the raw script put 0.46.17's helper
/// over fielded helpers' 8 MiB self-update cap). It must inflate to this
/// brand's copy of cli/k2 byte for byte (brand k2's is cli/k2 itself; any
/// other brand's has no k5-bridge section, `shell_for_this_brand`), and
/// `helper version` reads its version from the inflated head alone.
#[test]
fn embedded_cli_is_compressed_and_inflates_to_cli_k2() {
    use crate::core::{cli_deflated_len, cli_text, embedded_cli_version, VERSION};
    let raw = include_str!("../../../cli/k2");
    let ours = k2_brand::bridge::shell_for_this_brand(raw.as_bytes()).expect("this brand's copy of cli/k2");
    assert_eq!(cli_text().as_bytes(), &ours[..], "the embedded CLI is this brand's copy of cli/k2, byte for byte");
    if k2_brand::bridge::SERVE {
        assert_eq!(cli_text(), raw, "brand k2's embedded CLI is cli/k2, byte for byte");
    }
    let bridge = cli_text().contains("\n# >>> k5-bridge");
    assert_eq!(bridge, k2_brand::bridge::SERVE, "the k5-bridge section is brand k2's alone");
    assert_eq!(embedded_cli_version().as_deref(), Some(VERSION));
    let packed = cli_deflated_len();
    assert!(
        packed * 3 < raw.len(),
        "the embedded CLI should deflate to under a third of {} bytes, got {packed}",
        raw.len()
    );
    // What the helper spends on the CLI stays well inside the 8 MiB cap,
    // with room for the code (about 2.6 MB in 0.46.17).
    assert!(packed < 3 * 1024 * 1024, "embedded CLI is {packed} bytes compressed");
}

#[test]
fn cli_refresh_refuses_a_linked_directory_and_writes_nothing() {
    // ostree-style: /usr/local/bin is a link to another directory.
    let t = stale_box();
    std::fs::rename(t.p(CLI_DIR), t.p("/usr/local/bin-real")).unwrap();
    symlink(t.p("/usr/local/bin-real"), t.p(CLI_DIR)).unwrap();
    assert_eq!(skipped_for(&t), "directory is a link");
    assert_eq!(std::fs::read_to_string(t.p(&format!("/usr/local/bin-real/{CLI_FILE}"))).unwrap(), STALE_CLI);
    assert_eq!(std::fs::read_dir(t.p("/usr/local/bin-real")).unwrap().count(), 1, "no temp file left");

    // ...or /usr/local itself is the link.
    let t = stale_box();
    std::fs::rename(t.p("/usr/local"), t.p("/var/usrlocal")).unwrap();
    symlink(t.p("/var/usrlocal"), t.p("/usr/local")).unwrap();
    assert_eq!(skipped_for(&t), "directory is a link");
    assert_eq!(std::fs::read_to_string(t.p(&format!("/var/usrlocal/bin/{CLI_FILE}"))).unwrap(), STALE_CLI);
    // A regular file where the directory should be is not walked either.
    let t = box_root();
    std::fs::remove_dir(t.p(CLI_DIR)).unwrap();
    std::fs::write(t.p(CLI_DIR), "x").unwrap();
    assert_eq!(skipped_for(&t), "directory is a link");
}

#[test]
fn cli_refresh_refuses_a_writable_or_foreign_directory() {
    for mode in [0o775, 0o757, 0o777, 0o1777] {
        let t = stale_box();
        std::fs::set_permissions(t.p(CLI_DIR), std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(skipped_for(&t), "directory not root-owned", "{mode:o}");
        assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI, "{mode:o}");
    }
    // Real owner checks on: a directory owned by anyone but root (this
    // test's uid) is refused before the file is even looked at. (Called
    // past the caller check, which with real owners on would refuse this
    // test's non-root daemon.toml first.)
    let mut t = stale_box();
    t.ctx.real_owners = true;
    // SAFETY: no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        // Run as root (the build box), the temp dir is root's: hand it to
        // nobody so the case still holds.
        let c = std::ffi::CString::new(t.p(CLI_DIR).as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: NUL-terminated path.
        assert_eq!(unsafe { libc::lchown(c.as_ptr(), 65534, 65534) }, 0);
    }
    let daemon = crate::caller::Caller {
        pid: DAEMON_PID,
        uid: Some(K2_UID),
        user: Some("k2".into()),
        is_daemon: true,
        why_not: None,
    };
    let v = crate::core::cli_refresh(&t.ctx, &daemon).unwrap();
    assert_eq!(
        (v["result"].as_str(), v["reason"].as_str()),
        (Some("skipped"), Some("directory not root-owned"))
    );
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI);
}

#[test]
fn cli_refresh_refuses_a_writable_file() {
    for mode in [0o775, 0o757, 0o666] {
        let t = stale_box();
        std::fs::set_permissions(t.p(CLI_PATH), std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(skipped_for(&t), "file is group/other-writable", "{mode:o}");
        assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI);
    }
}

/// Aborts the test process (a loud failure, never a hang) unless the
/// returned sender is dropped within `secs`.
fn watchdog(secs: u64, what: &'static str) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
            rx.recv_timeout(std::time::Duration::from_secs(secs))
        {
            eprintln!("watchdog: {what}");
            std::process::abort();
        }
    });
    tx
}

#[test]
fn cli_refresh_never_hangs_on_a_fifo_or_device() {
    use std::ffi::CString;
    let t = stale_box();
    std::fs::remove_file(t.p(CLI_PATH)).unwrap();
    let c = CString::new(t.p(CLI_PATH).as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
    // The verb runs here (Ctx is not Send); a watchdog fails the run
    // loudly if it hangs.
    let done = watchdog(10, "cli-refresh hung on a FIFO");
    assert_eq!(skipped_for(&t), "not a regular file");
    drop(done);

    // The race the lstat can't see: the open itself is non-blocking and
    // checks the fd. A FIFO and a real device both refuse at once.
    let (tx, rx) = std::sync::mpsc::channel();
    let fifo_dir = t.p(CLI_DIR);
    std::thread::spawn(move || {
        let d = crate::fsx::Dir::open_root(&fifo_dir).unwrap();
        let a = d.open_regular(std::ffi::OsStr::new(CLI_FILE)).map(|_| ()).unwrap_err().kind();
        let b = d.read_file(std::ffi::OsStr::new(CLI_FILE), 1024).map(|_| ()).unwrap_err().kind();
        let dev = crate::fsx::Dir::open_root(std::path::Path::new("/dev")).unwrap();
        let c = dev.open_regular(std::ffi::OsStr::new("null")).map(|_| ()).unwrap_err().kind();
        let _ = tx.send((a, b, c));
    });
    let kinds = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("open_regular hung");
    assert_eq!(kinds, (io::ErrorKind::InvalidData, io::ErrorKind::InvalidData, io::ErrorKind::InvalidData));
}

#[test]
fn cli_refresh_never_writes_through_a_hard_link() {
    let t = stale_box();
    std::fs::hard_link(t.p(CLI_PATH), t.p("/etc/other-k2")).unwrap();
    assert_eq!(cli_json(&t.call(&["helper", "cli-refresh"]))["result"], "updated");
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), crate::core::cli_text());
    assert_eq!(std::fs::read_to_string(t.p("/etc/other-k2")).unwrap(), STALE_CLI, "the other link keeps its bytes");
}

/// The helper refreshes the brand's one name (`CLI_PATH`) and no other
/// file in `/usr/local/bin`: a stale CLI under an alias's name (`k2so`) or
/// another brand's (`k2`, `k5`, `xy`: each but this build's own) keeps its bytes.
#[test]
fn cli_refresh_writes_only_its_own_name() {
    let t = stale_box();
    let others: Vec<PathBuf> =
        ["k2so", "k2", "k5", "xy"].iter().filter(|n| **n != CLI_FILE).map(|n| t.p(&format!("{CLI_DIR}/{n}"))).collect();
    for p in &others {
        std::fs::write(p, STALE_CLI).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!(v["result"], "updated", "{v}");
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), crate::core::cli_text());
    for p in &others {
        assert_eq!(std::fs::read_to_string(p).unwrap(), STALE_CLI, "{} is not the helper's", p.display());
    }
}

#[test]
fn cli_refresh_with_a_planted_temp_name() {
    let tmp = format!("{CLI_DIR}/.{CLI_FILE}.k2tmp.{}", std::process::id());
    // A planted symlink at the temp name: removed (the link, not its
    // target), the CLI written, the target untouched.
    let t = stale_box();
    std::fs::write(t.p("/etc/victim"), "keep").unwrap();
    symlink(t.p("/etc/victim"), t.p(&tmp)).unwrap();
    assert_eq!(cli_json(&t.call(&["helper", "cli-refresh"]))["result"], "updated");
    assert_eq!(std::fs::read_to_string(t.p("/etc/victim")).unwrap(), "keep");
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), crate::core::cli_text());
    assert!(std::fs::symlink_metadata(t.p(&tmp)).is_err(), "temp name gone");
    // A planted directory: the call fails, nothing written, the
    // directory and what is in it stay.
    let t = stale_box();
    std::fs::create_dir(t.p(&tmp)).unwrap();
    std::fs::write(t.p(&format!("{tmp}/inner")), "keep").unwrap();
    let o = t.call(&["helper", "cli-refresh"]);
    assert_ne!(o.code, exit::OK, "{o:?}");
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI);
    assert_eq!(std::fs::read_to_string(t.p(&format!("{tmp}/inner"))).unwrap(), "keep");
}

#[test]
fn cli_refresh_refuses_a_file_over_16_mb() {
    let t = stale_box();
    let f = std::fs::OpenOptions::new().write(true).open(t.p(CLI_PATH)).unwrap();
    f.set_len(k2_root_proto::cli::CLI_MAX_BYTES + 1).unwrap();
    drop(f);
    assert_eq!(skipped_for(&t), "not the CLI this helper installs (over 16 MB)");
    assert_eq!(std::fs::metadata(t.p(CLI_PATH)).unwrap().len(), k2_root_proto::cli::CLI_MAX_BYTES + 1);
}

#[test]
fn cli_refresh_version_edge_cases() {
    let refused = [
        "#!/bin/bash\nK2_CLI_VERSION=\"0.40.148-rc1\"\n".to_string(),
        "#!/bin/bash\nK2_CLI_VERSION=\"0.040.148\"\n".to_string(),
        "#!/bin/bash\nK2_CLI_VERSION=\"0.40\"\n".to_string(),
        k2_root_proto::cli::marker_after_line(30),
    ];
    for text in &refused {
        let t = stale_box();
        std::fs::write(t.p(CLI_PATH), text).unwrap();
        assert_eq!(skipped_for(&t), "not the CLI this helper installs", "{:?}", &text[..text.len().min(60)]);
        assert_eq!(&std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), text);
    }
    for (text, from) in [
        ("#!/bin/bash\r\nK2_CLI_VERSION=\"0.40.148\"\r\n".to_string(), "0.40.148"),
        ("#!/bin/bash\nK2SO_CLI_VERSION=\"0.39.30\"\n".to_string(), "0.39.30"),
        (k2_root_proto::cli::marker_after_line(29), "0.40.148"),
    ] {
        let t = stale_box();
        std::fs::write(t.p(CLI_PATH), &text).unwrap();
        let v = cli_json(&t.call(&["helper", "cli-refresh"]));
        assert_eq!((v["result"].as_str(), v["from"].as_str()), (Some("updated"), Some(from)), "{v}");
    }
}

#[test]
fn cli_refresh_waits_for_the_helper_lock_self_update_holds() {
    use std::os::fd::AsRawFd;
    let mut t = stale_box();
    t.ctx.lock_timeout_ms = 5_000;
    let lock_path = t.p("/run/k2-root-helper.helper.lock");
    let hold = |ms: u64| {
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).unwrap();
        // SAFETY: fd owned by f.
        assert_eq!(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) }, 0);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let h = std::thread::spawn(move || {
            let _ = rx.recv_timeout(std::time::Duration::from_millis(ms));
            drop(f);
        });
        (tx, h)
    };
    // self-update and cli-refresh share the `helper` namespace lock: a
    // refresh waits for the update, then runs.
    let (_tx, h) = hold(600);
    let start = std::time::Instant::now();
    assert_eq!(cli_json(&t.call(&["helper", "cli-refresh"]))["result"], "updated");
    assert!(start.elapsed() >= std::time::Duration::from_millis(500), "{:?}", start.elapsed());
    h.join().unwrap();
    // Held past the deadline: busy, nothing written.
    std::fs::write(t.p(CLI_PATH), STALE_CLI).unwrap();
    t.ctx.lock_timeout_ms = 300;
    let (tx, h) = hold(10_000);
    let o = t.call(&["helper", "cli-refresh"]);
    assert_eq!(o.code, exit::STATE, "{o:?}");
    assert!(o.stderr.contains("busy"), "{}", o.stderr);
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI);
    tx.send(()).unwrap();
    h.join().unwrap();
}

#[test]
fn cli_refresh_belongs_to_the_first_system_daemon_only() {
    let set_toml = |t: &T, toml: &str| std::fs::write(t.p(DAEMON_TOML), toml).unwrap();
    // A second system daemon (this caller) behind another one: skipped.
    let t = stale_box();
    t.procs.0.borrow_mut().users.insert("k2a".into(), 1002);
    set_toml(
        &t,
        "[[daemon]]\nuser = \"k2a\"\nunit = \"k2a-daemon.service\"\nscope = \"system\"\n\
         [[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n",
    );
    assert_eq!(skipped_for(&t), format!("another daemon on this box owns {CLI_PATH} (the first system entry in daemon.toml)"));
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI);
    // A user-scope daemon: skipped.
    set_toml(&t, "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"user\"\n");
    assert_eq!(skipped_for(&t), format!("a user-scope daemon does not own {CLI_PATH}"));
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI);
    // The first system entry (a user-scope one listed before it is not a
    // system owner): refreshed.
    set_toml(
        &t,
        "[[daemon]]\nuser = \"k2a\"\nunit = \"k2a-daemon.service\"\nscope = \"user\"\n\
         [[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n",
    );
    assert_eq!(cli_json(&t.call(&["helper", "cli-refresh"]))["result"], "updated");
}

/// Root-only, Linux: real `fchown` to root:root, a file owned by another
/// user (the not-root-owned branch with real owner checks on), and a
/// device node at the path. Run on the build box as root:
/// `cargo test -p k2-root-helper -- --ignored cli_refresh_as_root`.
#[test]
#[ignore = "needs root (build box e2e)"]
fn cli_refresh_as_root() {
    // SAFETY: no preconditions.
    assert_eq!(unsafe { libc::geteuid() }, 0, "this test runs as root only");
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let chown = |p: &Path, uid: u32| {
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: NUL-terminated path.
        assert_eq!(unsafe { libc::lchown(c.as_ptr(), uid, uid) }, 0, "{p:?}");
    };
    let mut t = stale_box();
    t.ctx.real_owners = true;
    for d in ["/", "/usr", "/usr/local", "/usr/local/bin"] {
        chown(&t.p(d), 0);
    }
    // Stale, owned by a user: not root's file, never replaced.
    chown(&t.p(CLI_PATH), 65534);
    assert_eq!(skipped_for(&t), "not root-owned");
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), STALE_CLI);
    // Stale and root's (0700, a hand copy): refreshed to root:root 0755.
    chown(&t.p(CLI_PATH), 0);
    std::fs::set_permissions(t.p(CLI_PATH), std::fs::Permissions::from_mode(0o700)).unwrap();
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!((v["result"].as_str(), v["from"].as_str()), (Some("updated"), Some("0.40.148")), "{v}");
    let m = std::fs::metadata(t.p(CLI_PATH)).unwrap();
    assert_eq!((m.uid(), m.gid(), m.mode() & 0o7777), (0, 0, 0o755));
    assert_eq!(std::fs::read_to_string(t.p(CLI_PATH)).unwrap(), crate::core::cli_text());
    // A directory owned by a user: refused.
    chown(&t.p(CLI_DIR), 65534);
    assert_eq!(skipped_for(&t), "directory not root-owned");
    chown(&t.p(CLI_DIR), 0);
    // A character device at the path (same numbers as /dev/null): refused,
    // no hang, the node left alone.
    std::fs::remove_file(t.p(CLI_PATH)).unwrap();
    let c = std::ffi::CString::new(t.p(CLI_PATH).as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: NUL-terminated path; makedev(1, 3) is /dev/null.
    assert_eq!(unsafe { libc::mknod(c.as_ptr(), libc::S_IFCHR | 0o644, libc::makedev(1, 3)) }, 0);
    assert_eq!(skipped_for(&t), "not a regular file");
    assert!(std::fs::symlink_metadata(t.p(CLI_PATH)).unwrap().file_type().is_char_device());
}

#[test]
fn audit_lines_are_json_with_class_and_caller() {
    let t = box_root();
    ok(&t.call(&["mail", "systemctl", "restart"]));
    let line = t.audit.0.borrow().last().unwrap().clone();
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["ns"], "mail");
    assert_eq!(v["verb"], "mail systemctl restart");
    assert_eq!(v["class"], "open");
    assert_eq!(v["caller"]["pid"], DAEMON_PID);
    assert_eq!(v["result"], "ok");
}

// ── daemon (protocol 5, runtime stage H) ────────────────────────────────

const HANDOFF_DROPIN: &str = "/etc/systemd/system/k2-daemon.service.d/k2-handoff.conf";

fn reloads(t: &T) -> usize {
    t.non_query_calls()
        .iter()
        .filter(|c| c.as_str() == format!("{SYSTEMCTL} daemon-reload"))
        .count()
}

#[test]
fn handoff_dropin_install_is_canned_idempotent_and_reloads_once() {
    let t = box_root();
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["unit"], "k2-daemon.service");
    assert_eq!(v["changed"], true);
    let body = std::fs::read_to_string(t.p(HANDOFF_DROPIN)).unwrap();
    assert_eq!(body, k2_root_proto::templates::handoff_dropin());
    assert!(body.contains("\nKillMode=process\n"));
    assert!(body.contains("\nNotifyAccess=main\n"));
    assert!(body.contains("\nOOMPolicy=continue\n"));
    assert!(!body.contains("NotifyAccess=all"));
    let mode = std::fs::metadata(t.p(HANDOFF_DROPIN)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);
    assert_eq!(reloads(&t), 1);

    // Same bytes again: nothing rewritten, no second reload.
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["changed"], false);
    assert_eq!(reloads(&t), 1);

    // A doctored file is put back.
    std::fs::write(t.p(HANDOFF_DROPIN), "[Service]\nNotifyAccess=all\n").unwrap();
    ok(&t.call(&["daemon", "handoff-dropin", "install"]));
    assert_eq!(
        std::fs::read_to_string(t.p(HANDOFF_DROPIN)).unwrap(),
        k2_root_proto::templates::handoff_dropin()
    );
    assert_eq!(reloads(&t), 2);

    ok(&t.call(&["daemon", "handoff-dropin", "remove"]));
    assert!(!t.p(HANDOFF_DROPIN).exists());
    assert_eq!(reloads(&t), 3);
    // Removing nothing is fine and reloads nothing.
    ok(&t.call(&["daemon", "handoff-dropin", "remove"]));
    assert_eq!(reloads(&t), 3);
}

/// A box whose drop-in an older helper wrote in the K2 words: the same
/// lines, so install leaves it as it is (nothing rewritten, no reload) and
/// the daemon reads it as current.
#[test]
fn handoff_dropin_install_keeps_the_k2_form() {
    let t = box_root();
    std::fs::create_dir_all(t.p("/etc/systemd/system/k2-daemon.service.d")).unwrap();
    let k2 = k2_root_proto::templates::handoff_dropin_in(k2_root_proto::words::Words::K2);
    assert_ne!(k2, k2_root_proto::templates::handoff_dropin());
    std::fs::write(t.p(HANDOFF_DROPIN), k2).unwrap();
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["changed"], false);
    assert_eq!(std::fs::read_to_string(t.p(HANDOFF_DROPIN)).unwrap(), k2);
    assert_eq!(reloads(&t), 0);
    ok(&t.call(&["daemon", "handoff-dropin", "remove"]));
    assert!(!t.p(HANDOFF_DROPIN).exists());
}

/// A box updated from 0.46.0 holds the drop-in without `OOMPolicy=`; the
/// boot-time install must rewrite it (and reload) so an OOM-killed agent
/// no longer stops the whole daemon unit.
#[test]
fn handoff_dropin_install_upgrades_the_0_46_0_dropin() {
    let t = box_root();
    std::fs::create_dir_all(t.p("/etc/systemd/system/k2-daemon.service.d")).unwrap();
    let v0_46_0 = "# K2 runtime stage H (front-door hand-off). Written by k2-root-helper\n\
                   # `daemon handoff-dropin install`; remove with `... remove`.\n\
                   [Service]\n\
                   KillMode=process\n\
                   NotifyAccess=main\n\
                   ExecReload=/bin/kill -USR2 $MAINPID\n";
    std::fs::write(t.p(HANDOFF_DROPIN), v0_46_0).unwrap();
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["changed"], true);
    let body = std::fs::read_to_string(t.p(HANDOFF_DROPIN)).unwrap();
    assert_eq!(body, k2_root_proto::templates::handoff_dropin());
    assert!(body.contains("\nOOMPolicy=continue\n"));
    assert_eq!(reloads(&t), 1);
}

/// A box on the 0.46.5 drop-in (no ExecStop): install and every helper
/// upgrade rewrite it with the `k2-wait-mainpid` ExecStop and reload once,
/// so a stop after a hand-off waits for the successor.
#[test]
fn handoff_dropin_install_adds_the_wait_mainpid_execstop() {
    let t = box_root();
    std::fs::create_dir_all(t.p("/etc/systemd/system/k2-daemon.service.d")).unwrap();
    let v0_46_5 = "# K2 runtime stage H (front-door hand-off). Written by k2-root-helper\n\
                   # `daemon handoff-dropin install`; remove with `... remove`.\n\
                   [Service]\n\
                   KillMode=process\n\
                   NotifyAccess=main\n\
                   ExecReload=/bin/kill -USR2 $MAINPID\n\
                   OOMPolicy=continue\n\
                   RuntimeDirectory=k2\n\
                   RuntimeDirectoryMode=0700\n\
                   RuntimeDirectoryPreserve=yes\n";
    std::fs::write(t.p(HANDOFF_DROPIN), v0_46_5).unwrap();
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["changed"], true);
    let body = std::fs::read_to_string(t.p(HANDOFF_DROPIN)).unwrap();
    assert_eq!(body, k2_root_proto::templates::handoff_dropin());
    assert!(body.contains("\nExecStop=\nExecStop=/bin/sh -c "), "{body}");
    assert!(body.contains("' k2-wait-mainpid\n"), "{body}");
    assert_eq!(reloads(&t), 1);
}

/// 0.46.5: the file is already this build's, but systemd never loaded it
/// (an older helper's reload failed, or a hand edit): `install` reloads
/// once, through the helper, so the daemon needs no separate
/// daemon-reload step. A "no" (or any garbled answer) reloads nothing.
#[test]
fn handoff_dropin_install_reloads_an_unloaded_unchanged_dropin() {
    let t = box_root();
    ok(&t.call(&["daemon", "handoff-dropin", "install"]));
    assert_eq!(reloads(&t), 1);

    // Unchanged, systemd says its loaded config is current: no reload.
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["changed"], false);
    assert_eq!(v["reloaded"], false);
    assert_eq!(reloads(&t), 1);

    // Unchanged, systemd says NeedDaemonReload=yes: one reload.
    t.exec.0.borrow_mut().rules.push((
        SYSTEMCTL.to_string(),
        "NeedDaemonReload".to_string(),
        ExecOut {
            status: 0,
            stdout: b"yes\n".to_vec(),
            stderr: vec![],
        },
    ));
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["changed"], false);
    assert_eq!(v["reloaded"], true);
    assert_eq!(reloads(&t), 2);
    // The query names the caller's own unit from daemon.toml, nothing else.
    let q: Vec<String> = t
        .non_query_calls()
        .into_iter()
        .filter(|c| c.contains("NeedDaemonReload"))
        .collect();
    assert!(!q.is_empty());
    for c in &q {
        assert_eq!(
            c,
            &format!("{SYSTEMCTL} show -p NeedDaemonReload --value k2-daemon.service")
        );
    }

    // `remove` never asks: removing nothing reloads nothing.
    ok(&t.call(&["daemon", "handoff-dropin", "remove"]));
    let after_remove = reloads(&t);
    ok(&t.call(&["daemon", "handoff-dropin", "remove"]));
    assert_eq!(reloads(&t), after_remove);
}

#[test]
fn need_daemon_reload_answer_is_exactly_yes() {
    use crate::daemon_unit::needs_reload_answer;
    assert!(needs_reload_answer(b"yes\n"));
    assert!(needs_reload_answer(b"yes"));
    for no in [
        &b"no\n"[..],
        b"",
        b"\n",
        b"yes\n\n",
        b" yes\n",
        b"YES\n",
        b"yes please\n",
        b"NeedDaemonReload=yes\n",
    ] {
        assert!(!needs_reload_answer(no), "{:?}", String::from_utf8_lossy(no));
    }
}

/// A failing query never fails the verb (and adds no reload).
#[test]
fn handoff_dropin_install_survives_a_failing_reload_query() {
    let t = box_root();
    ok(&t.call(&["daemon", "handoff-dropin", "install"]));
    t.exec.0.borrow_mut().rules.push((
        SYSTEMCTL.to_string(),
        "NeedDaemonReload".to_string(),
        ExecOut {
            status: 1,
            stdout: vec![],
            stderr: b"Failed to connect to bus".to_vec(),
        },
    ));
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["reloaded"], false);
    assert_eq!(reloads(&t), 1);
}

#[test]
fn handoff_dropin_is_daemon_only() {
    let t = box_root();
    t.as_agent();
    for verb in ["install", "remove"] {
        let o = t.call(&["daemon", "handoff-dropin", verb]);
        assert_eq!(o.code, exit::NOT_DAEMON, "{verb}: {}", o.stderr);
    }
    assert!(!t.p(HANDOFF_DROPIN).exists());
    assert_eq!(reloads(&t), 0);
}

#[test]
fn handoff_dropin_refuses_a_linked_or_odd_dropin_dir() {
    let t = box_root();
    let elsewhere = t.p("/var/lib/elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    symlink(&elsewhere, t.p("/etc/systemd/system/k2-daemon.service.d")).unwrap();
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(
        std::fs::read_dir(&elsewhere).unwrap().next().is_none(),
        "nothing written through the link"
    );
    assert_eq!(reloads(&t), 0);

    // The drop-in file itself as a symlink is refused on install.
    std::fs::remove_file(t.p("/etc/systemd/system/k2-daemon.service.d")).unwrap();
    std::fs::create_dir_all(t.p("/etc/systemd/system/k2-daemon.service.d")).unwrap();
    symlink(t.p("/etc/shadow"), t.p(HANDOFF_DROPIN)).unwrap();
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(!t.p("/etc/shadow").exists(), "never written through the link");
}

#[test]
fn handoff_dropin_refuses_a_user_scope_daemon() {
    let t = box_root();
    let toml = "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"user\"\n";
    std::fs::write(t.p(DAEMON_TOML), toml).unwrap();
    // The user-scope MainPID lookup runs through `systemctl --user -M`.
    t.exec
        .0
        .borrow_mut()
        .main_pids
        .insert("k2-daemon.service".into(), DAEMON_PID);
    let o = t.call(&["daemon", "handoff-dropin", "install"]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("user-scope"), "{}", o.stderr);
    assert!(!t.p(HANDOFF_DROPIN).exists());
}

// The `apps` namespace (protocol 6) lives in its own file, same fakes.
#[path = "apps_tests.rs"]
mod apps_tests;

// The `engine sew` namespace (protocol 7) lives in its own file, same fakes.
#[path = "sew_tests.rs"]
mod sew_tests;
// K2's Podman bundle (protocol 8, lane P), same fakes.
#[path = "podman_tests.rs"]
mod podman_tests;

// The `front` namespace (protocol 8, front443) lives in its own file, same fakes.
#[path = "front_tests.rs"]
mod front_tests;

// The several-majors verbs (protocol 9, `namespaces.pgmajor`), same fakes.
#[path = "pg_major_tests.rs"]
mod pg_major_tests;

// The `creds` namespace (protocol 10, `k2 vault systemd-cred`), same fakes.
#[path = "creds_tests.rs"]
mod creds_tests;

// The `desktop` namespace (protocol 16, the virtual desktop's packages), same fakes.
#[path = "desktop_tests.rs"]
mod desktop_tests;

// The `agents` namespace (protocol 18, Agent Isolation M1b), same fakes.
#[path = "agents_tests.rs"]
mod agents_tests;

// The `agents` namespace, protocol 19 (Agent Isolation M2 B4 scopes), same test doubles.
#[path = "agents_scope_tests.rs"]
mod agents_scope_tests;

// `agents nft`, protocol 20 (Agent Isolation M2's log-only table), same test doubles.
#[path = "agents_nft_tests.rs"]
mod agents_nft_tests;

// `helper cli-refresh` and the brand's retired aliases, same fakes.
#[path = "cli_alias_tests.rs"]
mod cli_alias_tests;

// `helper hosted-claim-remove` (protocol 20), same fakes.
#[path = "hosted_claim_tests.rs"]
mod hosted_claim_tests;
// The `compliance` namespace (protocol 21, the report card's nft read), same fakes.
#[path = "compliance_tests.rs"]
mod compliance_tests;

#[cfg(test)]
#[path = "owner_reset_tests.rs"]
mod owner_reset_tests;

// `exec run|stop` and the `login` verbs (protocol 25, sudo for agents), same fakes.
#[path = "sudo_tests.rs"]
mod sudo_tests;
