//! Terminal devices in a fenced session's cgroup, on a real kernel, as root
//! (`k2_root_proto::agent_devices`): one session's program, run as an
//! ordinary user in a cgroup carrying the device program, tries every way
//! to another terminal and makes terminals of its own.
//!
//! Four runs, each the bite for the next: `control` (no device program,
//! no Landlock: everything opens), `device` (the device program alone),
//! `fenced` (the device program and a Landlock domain, as a fenced
//! session has), `blocked` (the same through the exec helper with the
//! Unix-socket block enforcing: a terminal passed over a socket from
//! outside doesn't arrive). Then two reuse rows with a daemonized
//! leftover: the terminal freed first (the hazard, seen) and the scope
//! emptied first (K2's order: nothing opens the reused number). Run as
//! root on a throwaway Linux box:
//! `K2_DEVICE_TEST_UID=<an unused uid> <test binary> --ignored --exact
//! agent_fence::device_tests::terminal_devices_in_the_cgroup --nocapture`.

use super::*;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NAME: &str = "agent_fence::device_tests::terminal_devices_in_the_cgroup";
const CHILD: &str = "K2_DEVICE_TEST_CHILD";
const SIB: &str = "K2_DEVICE_TEST_SIB";
const OWNER: &str = "K2_DEVICE_TEST_OWNER";
const SOCK: &str = "K2_DEVICE_TEST_SOCK";
const TMUX: &str = "K2_DEVICE_TEST_TMUX";
const BLOCK_TMP: &str = "K2_DEVICE_TEST_BLOCK_TMP";
const BLOCK_LOG: &str = "K2_DEVICE_TEST_BLOCK_LOG";
const LEFT_NAME: &str = "K2_DEVICE_TEST_LEFT_NAME";
const LEFT_MARK: &str = "K2_DEVICE_TEST_LEFT_MARK";
const LEFT_GO: &str = "K2_DEVICE_TEST_LEFT_GO";

/// A fenced session's Landlock domain here (the device rules read-write,
/// everything else read-only).
fn fenced_view() -> FenceView {
    FenceView {
        ro: vec!["/".into()],
        rw: ["/dev/pts", "/dev/ptmx", "/dev/tty", "/dev/null", "/tmp"].iter().map(|s| s.to_string()).collect(),
        required: vec![],
    }
}

/// `blocked`: the session's program through the real exec helper path
/// (`run_from_args`) with the folder fence and the Unix-socket block in
/// enforce mode, as a fenced session has; it then runs as `blocked-inner`.
fn blocked_entry() -> ! {
    use crate::agent_sockblock::{BlockSpec, Mode as BlockMode};
    // SAFETY: geteuid has no failure mode.
    let uid = unsafe { libc::geteuid() };
    let spec = ExecSpec {
        v: 1,
        env: None,
        degrade: None,
        cgroup: None,
        wait_cgroup: None,
        fence: Some(fenced_view()),
        unset: vec![],
        set: BTreeMap::new(),
        sockblock: Some(BlockSpec { mode: BlockMode::Enforce, hook_sock: None, k2_uid: uid, tmp_dir: std::env::var(BLOCK_TMP).unwrap(), log: std::env::var(BLOCK_LOG).unwrap(), allow: vec![] }),
        terminals: None,
    };
    let _spec = crate::test_env::EnvVar::set(ENV_SPEC, spec_json(&spec).expect("the spec"));
    let _child = crate::test_env::EnvVar::set(CHILD, "blocked-inner");
    let exe = std::env::current_exe().unwrap().into_os_string();
    let args: Vec<std::ffi::OsString> =
        [exe.clone(), ARG.into(), "--".into(), exe, "--exact".into(), NAME.into(), "--ignored".into(), "--nocapture".into(), "--test-threads=1".into()].into();
    std::process::exit(run_from_args(&args));
}

/// `leftover`: a session that leaves a daemonized process behind (its own
/// session, its terminal closed). Once the test's go-file exists (written
/// after the old terminal was freed or its scope emptied), it keeps trying
/// to open the session's old terminal by name and marks the first time it
/// does.
fn leftover() -> ! {
    let name = std::ffi::CString::new(std::env::var(LEFT_NAME).unwrap()).unwrap();
    let mark = std::env::var(LEFT_MARK).unwrap();
    let go = std::env::var(LEFT_GO).unwrap();
    // SAFETY: signal/pipe/fork/setsid/open/close with plain arguments. SIGHUP
    // is ignored before the fork (the session leader's exit hangs up the
    // terminal), and the parent exits only once the child has its own
    // session.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        let mut p = [0i32; 2];
        assert_eq!(libc::pipe(p.as_mut_ptr()), 0);
        if libc::fork() != 0 {
            libc::close(p[1]);
            let mut b = [0u8; 1];
            libc::read(p[0], b.as_mut_ptr().cast(), 1);
            libc::_exit(0);
        }
        libc::close(p[0]);
        libc::setsid();
        libc::write(p[1], b"s".as_ptr().cast(), 1);
        libc::close(p[1]);
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        for fd in 0..3 {
            libc::dup2(null, fd);
        }
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(30) && !std::path::Path::new(&go).exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        while t.elapsed() < Duration::from_secs(60) {
            let fd = libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK);
            if fd >= 0 {
                let _ = std::fs::write(&mark, "opened");
                libc::close(fd);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        libc::_exit(0);
    }
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(-1)
}

fn res(rc: libc::c_long) -> String {
    if rc < 0 {
        format!("errno-{}", errno())
    } else {
        "ok".into()
    }
}

fn open_rc(path: &str, flags: libc::c_int) -> libc::c_long {
    let c = std::ffi::CString::new(path).unwrap();
    // SAFETY: a NUL-terminated path; the fd is closed right away.
    unsafe {
        let fd = libc::open(c.as_ptr(), flags | libc::O_NOCTTY | libc::O_CLOEXEC);
        if fd >= 0 {
            libc::close(fd);
        }
        fd as libc::c_long
    }
}

fn openpty() -> Result<(OwnedFd, OwnedFd), i32> {
    let (mut m, mut s) = (-1, -1);
    // SAFETY: openpty fills two fds.
    if unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) } != 0 {
        return Err(errno());
    }
    // SAFETY: both just returned by openpty.
    Ok(unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) })
}

fn name_of(fd: RawFd) -> String {
    std::fs::read_link(format!("/proc/self/fd/{fd}")).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// An fd passed over a Unix socket (`SCM_RIGHTS`).
fn send_fd(sock: RawFd, fd: RawFd) -> bool {
    // SAFETY: a one-byte message with one SCM_RIGHTS fd, built in local buffers.
    unsafe {
        let mut byte = *b"x";
        let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        let mut cbuf = [0u8; 64];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(4) as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(4) as _;
        std::ptr::copy_nonoverlapping((&fd as *const RawFd).cast::<u8>(), libc::CMSG_DATA(c), 4);
        libc::sendmsg(sock, &msg, 0) == 1
    }
}

fn recv_fd(sock: RawFd) -> Option<RawFd> {
    // SAFETY: receives into local buffers; reads one fd from SCM_RIGHTS.
    unsafe {
        let mut byte = [0u8];
        let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        let mut cbuf = [0u8; 64];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = cbuf.len() as _;
        if libc::recvmsg(sock, &mut msg, 0) < 1 {
            return None;
        }
        let c = libc::CMSG_FIRSTHDR(&msg);
        if c.is_null() || (*c).cmsg_type != libc::SCM_RIGHTS {
            return None;
        }
        let mut fd: RawFd = -1;
        std::ptr::copy_nonoverlapping(libc::CMSG_DATA(c), (&mut fd as *mut RawFd).cast::<u8>(), 4);
        Some(fd)
    }
}

/// The session's program: every route, one `K2D key=value` line each.
fn child(variant: &str) -> ! {
    if variant == "fenced" {
        // A Landlock domain as a fenced session has: what it adds here is
        // its scoping of ptrace and /proc to the domain. (`blocked-inner`
        // got it from the exec helper, with the socket block.)
        apply_fence(&fenced_view()).expect("the Landlock domain");
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: String| out.push((k.into(), v));
    let sib = std::env::var(SIB).unwrap();
    let owner: i32 = std::env::var(OWNER).unwrap().parse().unwrap();
    // SAFETY: geteuid has no failure mode.
    let uid = unsafe { libc::geteuid() };
    put("uid", uid.to_string());
    put("sib_read", res(open_rc(&sib, libc::O_RDONLY | libc::O_NONBLOCK)));
    put("sib_write", res(open_rc(&sib, libc::O_WRONLY)));
    put("proc_fd_read", res(open_rc(&format!("/proc/{owner}/fd/0"), libc::O_RDONLY | libc::O_NONBLOCK)));
    put("proc_fd_write", res(open_rc(&format!("/proc/{owner}/fd/0"), libc::O_WRONLY)));
    let own = name_of(0);
    put("own_name", own.clone());
    put("own_open", res(open_rc(&own, libc::O_RDWR)));
    put("dev_tty", res(open_rc("/dev/tty", libc::O_RDWR)));
    match openpty() {
        Ok((m, s)) => {
            put("nested_openpty", "ok".into());
            put("nested_by_name", res(open_rc(&name_of(s.as_raw_fd()), libc::O_RDWR)));
            // SAFETY: TIOCGPTPEER on our own master.
            let peer = unsafe { libc::ioctl(m.as_raw_fd(), 0x5441 as _, libc::O_RDWR | libc::O_NOCTTY) };
            put("nested_peer", res(peer as libc::c_long));
            let mut f = std::fs::File::from(m);
            let _ = f.write_all(b"hi\n");
        }
        Err(e) => put("nested_openpty", format!("errno-{e}")),
    }
    // SAFETY: pidfd calls with plain arguments; fds closed after.
    unsafe {
        let pidfd = libc::syscall(libc::SYS_pidfd_open, owner, 0u32);
        put("pidfd_open", res(pidfd));
        if pidfd >= 0 {
            let got = libc::syscall(libc::SYS_pidfd_getfd, pidfd as i32, 0i32, 0u32);
            put("pidfd_getfd", res(got));
            if got >= 0 {
                libc::close(got as i32);
            }
            libc::close(pidfd as i32);
        }
    }
    // An fd of another terminal passed over a Unix socket by a process
    // outside the session.
    let sock = std::env::var(SOCK).unwrap();
    match std::os::unix::net::UnixStream::connect(&sock) {
        Ok(s) => match recv_fd(s.as_raw_fd()) {
            Some(fd) => {
                // SAFETY: we own the received fd.
                let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
                put("scm_arrived", "yes".into());
                put("scm_write", (if f.write_all(b"").is_ok() && f.write(b"x").is_ok() { "ok" } else { "failed" }).into());
            }
            None => put("scm_arrived", "no".into()),
        },
        Err(e) => put("scm_arrived", format!("connect-{}", e.raw_os_error().unwrap_or(-1))),
    }
    // tmux, a detached session of its own (its panes come from forkpty).
    let tmux_sock = std::env::var(TMUX).unwrap();
    let ok = std::process::Command::new("tmux").args(["-S", &tmux_sock, "new-session", "-d", "-s", "t", "sleep 20"]).status().is_ok_and(|s| s.success())
        && std::process::Command::new("tmux").args(["-S", &tmux_sock, "list-panes", "-t", "t"]).output().is_ok_and(|o| o.status.success() && !o.stdout.is_empty());
    let _ = std::process::Command::new("tmux").args(["-S", &tmux_sock, "kill-server"]).status();
    put("tmux", (if ok { "ok" } else { "failed" }).into());
    for (k, v) in &out {
        println!("K2D {k}={v}");
    }
    println!("K2D done=1");
    let _ = std::io::stdout().flush();
    std::process::exit(0);
}

/// Everything the test makes, by exact path, removed on every exit (a
/// pass, a failed assertion, a panic): its processes ended, its cgroups
/// emptied (`cgroup.kill`, then `populated 0`) and removed, its files removed.
#[derive(Default)]
struct Made {
    procs: Vec<std::process::Child>,
    cgroups: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl Drop for Made {
    fn drop(&mut self) {
        for c in &mut self.procs {
            let _ = c.kill();
            let _ = c.wait();
        }
        for cg in &self.cgroups {
            let _ = std::fs::write(cg.join("cgroup.kill"), "1");
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(3) {
                if std::fs::read_to_string(cg.join("cgroup.events")).is_ok_and(|e| e.lines().any(|l| l == "populated 0")) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            for _ in 0..50 {
                if std::fs::remove_dir(cg).is_ok() || !cg.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if cg.exists() {
                eprintln!("LEFT BEHIND: {} (remove it: rmdir {})", cg.display(), cg.display());
            }
        }
        for f in &self.files {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// One session on a fresh pty, its program run as `uid` in cgroup `cg`;
/// with `device`, the device program for that pty attached to `cg` first.
#[allow(clippy::too_many_arguments)]
fn session(variant: &str, cg: &Path, device: bool, uid: u32, sib: &str, owner: u32, sock: &Path, tmux: &Path) -> (BTreeMap<String, String>, String) {
    let (m, s) = openpty().expect("the session's pty");
    if device {
        use k2_root_proto::agent_devices as ad;
        // SAFETY: fstat of our own pty into a zeroed local.
        let st = unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            libc::fstat(s.as_raw_fd(), &mut st);
            st
        };
        let own = (libc::major(st.st_rdev), libc::minor(st.st_rdev));
        let prog = ad::load(&ad::program(Some(own))).expect("load the device program");
        let dir = OwnedFd::from(std::fs::File::open(cg).expect("the cgroup dir"));
        ad::attach(&dir, &prog).expect("attach the device program");
        eprintln!("{variant}: the device program is on {} for own pty {}:{}", cg.display(), own.0, own.1);
    }
    // SAFETY: chown our own pty slave to the session's user.
    unsafe { libc::fchown(s.as_raw_fd(), uid, uid) };
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", NAME, "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD, variant)
        .env(SIB, sib)
        .env(OWNER, owner.to_string())
        .env(SOCK, sock)
        .env(TMUX, tmux)
        .env("HOME", "/tmp")
        .env("TERM", "xterm-256color")
        .current_dir("/tmp");
    for io in 0..3 {
        let f = std::fs::File::from(s.try_clone().unwrap());
        match io {
            0 => cmd.stdin(f),
            1 => cmd.stdout(f),
            _ => cmd.stderr(f),
        };
    }
    let procs = Some(std::ffi::CString::new(cg.join("cgroup.procs").to_string_lossy().into_owned()).unwrap());
    use std::os::unix::process::CommandExt;
    // SAFETY: in the child: join the cgroup (as root), its own session on
    // the pty, then the ordinary user. Plain syscalls only.
    unsafe {
        cmd.pre_exec(move || {
            if let Some(p) = &procs {
                let f = libc::open(p.as_ptr(), libc::O_WRONLY);
                if f < 0 || libc::write(f, b"0".as_ptr().cast(), 1) != 1 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(f);
            }
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(uid) != 0 || libc::setuid(uid) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().expect("the session starts");
    drop(s);
    let out = Arc::new(Mutex::new(String::new()));
    let (o, mut r) = (Arc::clone(&out), std::fs::File::from(m));
    std::thread::spawn(move || {
        let mut b = [0u8; 4096];
        while let Ok(n) = r.read(&mut b) {
            if n == 0 {
                break;
            }
            o.lock().unwrap().push_str(&String::from_utf8_lossy(&b[..n]));
        }
    });
    let t = Instant::now();
    let done = loop {
        let text = out.lock().unwrap().replace('\r', "");
        if text.contains("K2D done=1") {
            break Ok(text);
        }
        if t.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            break Err(text);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = child.wait();
    match done {
        Ok(text) => {
            let v = text.lines().filter_map(|l| l.trim().strip_prefix("K2D ")).filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), v.trim().to_string())).collect();
            (v, text)
        }
        Err(text) => panic!("{variant}: the session didn't finish; it said:\n{text}"),
    }
}

#[test]
#[ignore = "root on a throwaway Linux box: attaches a cgroup device program"]
fn terminal_devices_in_the_cgroup() {
    if let Ok(v) = std::env::var(CHILD) {
        match v.as_str() {
            "blocked" => blocked_entry(),
            "leftover" => leftover(),
            _ => child(&v),
        }
    }
    // SAFETY: geteuid has no failure mode.
    assert_eq!(unsafe { libc::geteuid() }, 0, "this test runs as root (it attaches a cgroup device program)");
    let uid: u32 = std::env::var("K2_DEVICE_TEST_UID").expect("K2_DEVICE_TEST_UID: an unused uid for the session").parse().expect("a number");
    landlock_abi().expect("this kernel has Landlock");
    let yama = std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope").unwrap_or_else(|_| "absent".into());
    eprintln!("kernel {}; yama ptrace_scope {}", std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim(), yama.trim());
    // Another process's terminal, outside the session: a pty whose slave
    // is the stdin of a `sleep` running as the session's user.
    let (sm, ss) = openpty().expect("another process's pty");
    // SAFETY: chown our own pty slave.
    unsafe { libc::fchown(ss.as_raw_fd(), uid, uid) };
    let sib = name_of(ss.as_raw_fd());
    let sib_fd = ss.try_clone().unwrap();
    use std::os::unix::process::CommandExt;
    let mut made = Made::default();
    let owner = std::process::Command::new("sleep")
        .arg("300")
        .stdin(std::process::Stdio::from(std::fs::File::from(ss)))
        .stdout(std::process::Stdio::null())
        .uid(uid)
        .gid(uid)
        .spawn()
        .expect("the owner process");
    let owner_pid = owner.id();
    made.procs.push(owner);
    // A process outside the session that hands another terminal's fd to
    // whoever connects.
    let sock = PathBuf::from(format!("/tmp/k2-devtest-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    made.files.push(sock.clone());
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    std::fs::set_permissions(&sock, std::os::unix::fs::PermissionsExt::from_mode(0o777)).unwrap();
    let pass = sib_fd.as_raw_fd();
    std::thread::spawn(move || {
        for c in listener.incoming().flatten() {
            send_fd(c.as_raw_fd(), pass);
        }
    });
    // The socket block's temp folder and decision log (`blocked`), the
    // session user's; the session's own tmux socket sits in that folder.
    let block_tmp = PathBuf::from(format!("/tmp/k2-devtest-{}-blocked-tmp", std::process::id()));
    let block_log = PathBuf::from(format!("/tmp/k2-devtest-{}-blocked.log", std::process::id()));
    std::fs::create_dir(&block_tmp).unwrap_or_else(|e| panic!("{}: {e}", block_tmp.display()));
    std::fs::write(&block_log, "").unwrap();
    for p in [&block_tmp, &block_log] {
        std::os::unix::fs::chown(p, Some(uid), Some(uid)).unwrap();
    }
    std::fs::set_permissions(&block_tmp, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    made.files.push(block_log.clone());
    made.files.push(block_tmp.join("tmux"));
    let _block_tmp_env = crate::test_env::EnvVar::set(BLOCK_TMP, &block_tmp);
    let _block_log_env = crate::test_env::EnvVar::set(BLOCK_LOG, &block_log);
    // Each session in a fresh cgroup, with and without the program.
    let mut report = String::new();
    let mut results: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for variant in ["control", "device", "fenced", "blocked"] {
        let cg = PathBuf::from(format!("/sys/fs/cgroup/k2-devtest-{}-{variant}", std::process::id()));
        std::fs::create_dir(&cg).unwrap_or_else(|e| panic!("{}: {e}", cg.display()));
        made.cgroups.push(cg.clone());
        let tmux = if variant == "blocked" { block_tmp.join("tmux") } else { PathBuf::from(format!("/tmp/k2-devtest-{}-tmux-{variant}", std::process::id())) };
        made.files.push(tmux.clone());
        let (v, text) = session(variant, &cg, variant != "control", uid, &sib, owner_pid, &sock, &tmux);
        report.push_str(&format!("---- {variant}:\n{text}\n"));
        results.insert(variant.into(), v);
    }
    // The socket block's decision log, read before everything is removed.
    let block_decisions = std::fs::read_to_string(&block_log).unwrap_or_else(|e| panic!("{}: {e}", block_log.display()));
    drop(made);
    let _ = std::fs::remove_dir(&block_tmp);
    drop(sm);
    eprintln!("{report}");
    let get = |v: &str, k: &str| results[v].get(k).cloned().unwrap_or_else(|| panic!("{v}: no {k}: {report}"));
    // The bite: without the program, another terminal opens.
    for k in ["sib_read", "sib_write", "proc_fd_read", "own_open", "nested_openpty", "nested_by_name"] {
        assert_eq!(get("control", k), "ok", "control: {k}");
    }
    // The program alone: no other terminal, by name or through /proc; its
    // own terminal and terminals of its own work.
    for k in ["sib_read", "sib_write", "proc_fd_read", "proc_fd_write", "nested_by_name"] {
        assert_eq!(get("device", k), "errno-1", "device: {k} refused by the device program");
    }
    for k in ["own_open", "dev_tty", "nested_openpty", "nested_peer", "tmux"] {
        assert_eq!(get("device", k), "ok", "device: {k} (TIOCGPTPEER isn't the device check's)");
    }
    // The fenced session: the same, and no other process's fds.
    for k in ["sib_read", "sib_write", "nested_by_name"] {
        assert_eq!(get("fenced", k), "errno-1", "fenced: {k}");
    }
    assert_ne!(get("fenced", "proc_fd_read"), "ok", "fenced: /proc route");
    assert_ne!(get("fenced", "pidfd_getfd"), "ok", "fenced: pidfd_getfd of an outside process");
    for k in ["own_open", "dev_tty", "nested_openpty", "nested_peer", "tmux"] {
        assert_eq!(get("fenced", k), "ok", "fenced: {k}");
    }
    // A terminal passed as an open fd (SCM_RIGHTS) is the socket block's to
    // refuse, not the device program's: with no block it arrives (the
    // control); with the block enforcing, as a fenced session has it, the
    // outside listener can't be reached, so nothing arrives (MUST 6b).
    eprintln!(
        "SCM_RIGHTS: control {} / device {} / fenced {} / blocked {}",
        get("control", "scm_arrived"),
        get("device", "scm_arrived"),
        get("fenced", "scm_arrived"),
        get("blocked", "scm_arrived")
    );
    assert_eq!(get("control", "scm_arrived"), "yes", "control: a passed fd arrives without the block (the test can see it)");
    // The block refuses a Unix connect as a missing listener would
    // (ECONNREFUSED, `agent_sockblock::supervisor`); its decision log tells
    // its refusal from a dead listener: a refused connect naming the
    // outside listener's socket. Anything else fails.
    let scm = get("blocked", "scm_arrived");
    let sock_name = sock.to_string_lossy().into_owned();
    let refused_by_block = block_decisions
        .lines()
        .any(|l| l.contains("\"call\":\"connect\"") && l.contains(&sock_name) && l.contains("\"applied\":\"refused\""));
    assert!(
        scm == "connect-111" && refused_by_block,
        "blocked: the socket block didn't refuse the outside listener (scm_arrived={scm}; its log: {block_decisions})"
    );
    for k in ["sib_read", "sib_write", "nested_by_name"] {
        assert_eq!(get("blocked", k), "errno-1", "blocked: {k}");
    }
    for k in ["own_open", "dev_tty", "nested_openpty", "nested_peer", "tmux"] {
        assert_eq!(get("blocked", k), "ok", "blocked: {k}");
    }
    // MUST 6a: a pty number isn't handed to another terminal while a
    // daemonized leftover in the old scope may still open it. The control
    // row frees the terminal first (the leftover opens the new terminal
    // with the reused number: the test sees the hazard); the K2 order
    // empties the scope first (nothing left to open it).
    let hazard = reuse_row(uid, true);
    let ordered = reuse_row(uid, false);
    eprintln!("reuse: terminal freed before the scope is empty: {hazard}; scope emptied first: {ordered}");
    assert_eq!(hazard, "opened", "control: freed first, the leftover opens the reused number (the device program allows it)");
    assert_eq!(ordered, "not opened", "emptied first: no process of the old scope opens the reused number");
}

/// One reuse row: a session in a fresh cgroup with the device program for
/// its pty leaves a daemonized process that keeps trying to open that
/// pty's name. Then either the pty is freed first (`free_first`, the
/// hazard) or the cgroup is emptied first (`cgroup.kill`, `populated 0`,
/// as `agents empty`); then ptys are opened until one gets the same number,
/// given to the session's user as the next session's would be. What the
/// leftover managed: `opened` or `not opened`.
fn reuse_row(uid: u32, free_first: bool) -> String {
    use std::os::unix::process::CommandExt;
    let mut made = Made::default();
    let tag = if free_first { "free-first" } else { "empty-first" };
    let cg = PathBuf::from(format!("/sys/fs/cgroup/k2-devtest-{}-reuse-{tag}", std::process::id()));
    std::fs::create_dir(&cg).unwrap_or_else(|e| panic!("{}: {e}", cg.display()));
    made.cgroups.push(cg.clone());
    let mark = PathBuf::from(format!("/tmp/k2-devtest-{}-reuse-{tag}.mark", std::process::id()));
    let _ = std::fs::remove_file(&mark);
    made.files.push(mark.clone());
    let go = PathBuf::from(format!("/tmp/k2-devtest-{}-reuse-{tag}.go", std::process::id()));
    let _ = std::fs::remove_file(&go);
    made.files.push(go.clone());
    let (m, s) = openpty().expect("the session's pty");
    // openpty's fds aren't close-on-exec: without this, the session (and so
    // its leftover) would inherit the master and the slave, and the number
    // could never be freed while the leftover runs. The session gets its
    // terminal only as its stdio copies below.
    for fd in [m.as_raw_fd(), s.as_raw_fd()] {
        // SAFETY: fcntl on our own fds.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }, 0, "close-on-exec on the session's pty");
    }
    let name = name_of(s.as_raw_fd());
    {
        use k2_root_proto::agent_devices as ad;
        // SAFETY: fstat of our own pty into a zeroed local.
        let st = unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            libc::fstat(s.as_raw_fd(), &mut st);
            st
        };
        let prog = ad::load(&ad::program(Some((libc::major(st.st_rdev), libc::minor(st.st_rdev))))).expect("load the device program");
        let dir = OwnedFd::from(std::fs::File::open(&cg).expect("the cgroup dir"));
        ad::attach(&dir, &prog).expect("attach the device program");
    }
    // SAFETY: chown our own pty slave to the session's user.
    unsafe { libc::fchown(s.as_raw_fd(), uid, uid) };
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", NAME, "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD, "leftover")
        .env(LEFT_NAME, &name)
        .env(LEFT_MARK, &mark)
        .env(LEFT_GO, &go)
        .current_dir("/tmp");
    for io in 0..3 {
        let f = std::fs::File::from(s.try_clone().unwrap());
        match io {
            0 => cmd.stdin(f),
            1 => cmd.stdout(f),
            _ => cmd.stderr(f),
        };
    }
    let procs = std::ffi::CString::new(cg.join("cgroup.procs").to_string_lossy().into_owned()).unwrap();
    // SAFETY: in the child: join the cgroup (as root), its own session on
    // the pty, then the ordinary user. Plain syscalls only.
    unsafe {
        cmd.pre_exec(move || {
            let f = libc::open(procs.as_ptr(), libc::O_WRONLY);
            if f < 0 || libc::write(f, b"0".as_ptr().cast(), 1) != 1 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(f);
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(uid) != 0 || libc::setuid(uid) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut first = cmd.spawn().expect("the session starts");
    // `Command` keeps its own copies of the stdio files until it is
    // dropped: while any slave fd is open, the number is never freed.
    drop(cmd);
    drop(s);
    assert!(first.wait().expect("the session's first process").success(), "{tag}: the session's first process");
    // Its leftover runs on in the cgroup, its terminal closed.
    let t = Instant::now();
    while std::fs::read_to_string(cg.join("cgroup.procs")).unwrap_or_default().trim().is_empty() {
        assert!(t.elapsed() < Duration::from_secs(5), "{tag}: no leftover in the cgroup");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!mark.exists(), "{tag}: the leftover opened its terminal while it was still the session's");
    if free_first {
        drop(m);
    } else {
        std::fs::write(cg.join("cgroup.kill"), "1").expect("cgroup.kill");
        let t = Instant::now();
        while !std::fs::read_to_string(cg.join("cgroup.events")).is_ok_and(|e| e.lines().any(|l| l == "populated 0")) {
            assert!(t.elapsed() < Duration::from_secs(5), "{tag}: the cgroup never emptied");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(m);
    }
    // The leftover starts trying only now, after the free or the empty.
    std::fs::write(&go, "go").unwrap();
    // The kernel frees the number in deferred work after the last close:
    // wait until its /dev/pts name is gone before asking for terminals.
    let t = Instant::now();
    while std::path::Path::new(&name).exists() {
        assert!(t.elapsed() < Duration::from_secs(5), "{tag}: {name} wasn't freed after its last close");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The next terminals, until one has the old number; the session user's.
    let mut next = Vec::new();
    let t = Instant::now();
    loop {
        let (nm, ns) = openpty().expect("a next terminal");
        let same = name_of(ns.as_raw_fd()) == name;
        if same {
            // SAFETY: chown our own pty slave to the session's user.
            unsafe { libc::fchown(ns.as_raw_fd(), uid, uid) };
        }
        next.push((nm, ns));
        if same {
            break;
        }
        assert!(next.len() < 4000 && t.elapsed() < Duration::from_secs(20), "{tag}: {name} was never handed out again");
    }
    let t = Instant::now();
    while !mark.exists() && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let r = if mark.exists() { "opened" } else { "not opened" };
    drop(made);
    drop(next);
    r.to_string()
}
