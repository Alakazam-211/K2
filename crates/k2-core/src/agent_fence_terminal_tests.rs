//! Fenced sessions' terminal devices on a real kernel, through the real
//! exec helper ([`run_from_args`]) on a pty this test holds the master of
//! (as k2-ptyd does): what the session's program can open of a terminal it
//! doesn't own (another process's pty by its /dev/pts name and through
//! /proc/<pid>/fd), its own terminal, terminals it makes itself, the
//! and the spec read whole first.
//!
//! Every test here is `#[ignore]`: it needs Linux with Landlock. The device
//! mode (a cgroup device program, root) is `agent_fence::device_tests`.

use super::*;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HELPER_ENV: &str = "K2_TEST_TERMINAL_HELPER";
const PROGRAM_ENV: &str = "K2_TEST_TERMINAL_PROGRAM";
const SIB_ENV: &str = "K2_TEST_TERMINAL_SIB";
const OWNER_ENV: &str = "K2_TEST_TERMINAL_OWNER";
const SEP: char = '\u{1f}';

fn errno_of(rc: libc::c_int) -> Result<OwnedFd, i32> {
    if rc < 0 {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1))
    } else {
        // SAFETY: just opened, owned here.
        Ok(unsafe { OwnedFd::from_raw_fd(rc) })
    }
}

fn open(path: &str, flags: libc::c_int) -> Result<OwnedFd, i32> {
    let c = std::ffi::CString::new(path).unwrap();
    // SAFETY: a NUL-terminated path.
    errno_of(unsafe { libc::open(c.as_ptr(), flags | libc::O_NOCTTY | libc::O_CLOEXEC) })
}

fn openpty() -> Result<(OwnedFd, OwnedFd), i32> {
    let (mut m, mut s) = (-1, -1);
    // SAFETY: openpty fills two fds.
    if unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) } != 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1));
    }
    // SAFETY: both just returned by openpty.
    Ok(unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) })
}

fn name_of(fd: &OwnedFd) -> String {
    std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap().to_string_lossy().into_owned()
}

fn res<T>(r: &Result<T, i32>) -> String {
    match r {
        Ok(_) => "ok".into(),
        Err(e) => format!("errno-{e}"),
    }
}

fn rc(r: libc::c_long) -> String {
    if r < 0 {
        format!("errno-{}", std::io::Error::last_os_error().raw_os_error().unwrap_or(-1))
    } else {
        "ok".into()
    }
}

// ── inside the session ────────────────────────────────────────────────

/// The checks the session's program runs, one `K2T key=value` line each.
fn program_checks() -> ! {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: String| out.push((k.to_string(), v));
    let sib = std::env::var(SIB_ENV).unwrap_or_default();
    put("sib_name", (if std::path::Path::new(&sib).exists() { "present" } else { "missing" }).into());
    put("sib_read", res(&open(&sib, libc::O_RDONLY | libc::O_NONBLOCK)));
    put("sib_write", res(&open(&sib, libc::O_WRONLY)));
    let owner = std::env::var(OWNER_ENV).unwrap_or_default();
    put("proc_fd", res(&open(&format!("/proc/{owner}/fd/0"), libc::O_RDONLY | libc::O_NONBLOCK)));
    let own = std::fs::read_link("/proc/self/fd/0").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    put("own_name", own.clone());
    put("own_open", res(&open(&own, libc::O_RDWR)));
    put("dev_tty", res(&open("/dev/tty", libc::O_RDWR)));
    match openpty() {
        Ok((m, s)) => {
            put("nested_openpty", "ok".into());
            put("nested_by_name", res(&open(&name_of(&s), libc::O_RDWR)));
            // SAFETY: TIOCGPTPEER on our own master.
            put("nested_peer", res(&errno_of(unsafe { libc::ioctl(m.as_raw_fd(), 0x5441 as _, libc::O_RDWR | libc::O_NOCTTY) })));
        }
        Err(e) => put("nested_openpty", format!("errno-{e}")),
    }
    let mut pts: Vec<String> = std::fs::read_dir("/dev/pts").map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    pts.sort();
    put("pts_list", pts.join(","));
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for k in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb", "NoNewPrivs"] {
        let v = status.lines().find_map(|l| l.strip_prefix(&format!("{k}:"))).map(|v| v.trim().to_string()).unwrap_or_else(|| "?".into());
        put(k, v);
    }
    // SAFETY (all below): raw calls with harmless arguments; failures are the point.
    unsafe {
        put("unshare_user", rc(libc::unshare(libc::CLONE_NEWUSER) as libc::c_long));
        put("unshare_mnt", rc(libc::unshare(libc::CLONE_NEWNS) as libc::c_long));
        put("mount", rc(libc::mount(c"none".as_ptr(), c"/tmp".as_ptr(), c"tmpfs".as_ptr(), 0, std::ptr::null()) as libc::c_long));
        let nsfd = libc::open(c"/proc/self/ns/user".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
        put("setns", rc(libc::setns(nsfd, 0) as libc::c_long));
        put("pivot_root", rc(libc::syscall(libc::SYS_pivot_root, c"/".as_ptr(), c"/".as_ptr())));
        put("clone3", rc(libc::syscall(435, std::ptr::null::<u8>(), 0usize)));
        #[cfg(target_arch = "x86_64")]
        {
            put("x32_unshare", rc(libc::syscall(272 | 0x4000_0000, libc::CLONE_NEWUSER)));
            let r: i64;
            // The 32-bit entry: i386's unshare (310) with CLONE_NEWUSER.
            // (rbx is LLVM's: swapped in and out around the call.)
            std::arch::asm!(
                "xchg {a}, rbx",
                "int 0x80",
                "xchg {a}, rbx",
                a = inout(reg) 0x1000_0000i64 => _,
                inlateout("rax") 310i64 => r,
                out("r8") _, out("r9") _, out("r10") _, out("r11") _,
                options(nostack)
            );
            put("i386_unshare", if r < 0 { format!("errno-{}", -r) } else { "ok".into() });
        }
    }
    for (k, v) in &out {
        println!("K2T {k}={v}");
    }
    println!("K2T done=1");
    let _ = std::io::stdout().flush();
    std::process::exit(0);
}

/// The entry points this test binary is re-run as: the exec helper (the
/// session's first process), or the session's program.
fn child_entry() {
    if let Ok(argv) = std::env::var(HELPER_ENV) {
        let mut args: Vec<std::ffi::OsString> = vec!["k2-test-helper".into(), ARG.into(), "--".into()];
        args.extend(argv.split(SEP).map(std::ffi::OsString::from));
        // SAFETY: the variable is ours; the helper reads its spec from ENV_SPEC.
        unsafe { std::env::remove_var(HELPER_ENV) };
        std::process::exit(run_from_args(&args));
    }
    match std::env::var(PROGRAM_ENV).as_deref() {
        Ok("checks") => program_checks(),
        _ => {}
    }
}

// ── the test's side ───────────────────────────────────────────────────

/// A session started through the exec helper on a pty whose master this
/// test holds: its output collected, keys and sizes sent.
struct Session {
    master: std::fs::File,
    out: Arc<Mutex<String>>,
    child: std::process::Child,
}

impl Session {
    /// The session's program is this test binary, run as `program`.
    fn start(test: &str, spec: &ExecSpec, program: &str, env: &[(&str, String)]) -> Session {
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let argv = [exe.as_str(), "--exact", test, "--ignored", "--nocapture", "--test-threads=1"];
        let mut env = env.to_vec();
        env.push((PROGRAM_ENV, program.to_string()));
        Self::start_program(test, spec, &argv, &env)
    }

    /// The session's program is `argv`; the helper is this test binary
    /// re-run as `test`.
    fn start_program(test: &str, spec: &ExecSpec, argv: &[&str], env: &[(&str, String)]) -> Session {
        let (m, s) = openpty().expect("the session's pty");
        let exe = std::env::current_exe().unwrap();
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["--exact", test, "--ignored", "--nocapture", "--test-threads=1"])
            .env(HELPER_ENV, argv.join(&SEP.to_string()))
            .env(ENV_SPEC, spec_json(spec).unwrap());
        for (k, v) in env {
            cmd.env(k, v);
        }
        for io in 0..3 {
            let f = std::fs::File::from(s.try_clone().unwrap());
            match io {
                0 => cmd.stdin(f),
                1 => cmd.stdout(f),
                _ => cmd.stderr(f),
            };
        }
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid and the controlling terminal in the child, as k2-ptyd does.
        unsafe {
            cmd.pre_exec(move || {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                Ok(())
            });
        }
        let child = cmd.spawn().expect("the session starts");
        drop(s);
        let master = std::fs::File::from(m);
        let out = Arc::new(Mutex::new(String::new()));
        let (o, mut r) = (Arc::clone(&out), master.try_clone().unwrap());
        std::thread::spawn(move || {
            let mut b = [0u8; 4096];
            while let Ok(n) = r.read(&mut b) {
                if n == 0 {
                    break;
                }
                o.lock().unwrap().push_str(&String::from_utf8_lossy(&b[..n]));
            }
        });
        Session { master, out, child }
    }

    fn text(&self) -> String {
        self.out.lock().unwrap().replace('\r', "")
    }

    fn wait_for(&self, needle: &str, within: Duration) -> String {
        let t = Instant::now();
        loop {
            let s = self.text();
            if s.contains(needle) {
                return s;
            }
            assert!(t.elapsed() < within, "waited {within:?} for {needle:?}; the session said:\n{s}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn values(&self) -> BTreeMap<String, String> {
        self.text().lines().filter_map(|l| l.trim().strip_prefix("K2T ")).filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), v.trim().to_string())).collect()
    }

    fn resize(&self, rows: u16, cols: u16) {
        let w = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: a size onto our master, as k2-ptyd's resize does.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &w) };
    }

    fn finish(mut self) -> (i32, String) {
        let t = Instant::now();
        let st = loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                break st;
            }
            if t.elapsed() > Duration::from_secs(30) {
                let _ = self.child.kill();
                panic!("the session didn't end; it said:\n{}", self.text());
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        std::thread::sleep(Duration::from_millis(100));
        (st.code().unwrap_or(-1), self.text())
    }
}

/// The box: a scratch home (not in the temp folder, which a sandbox may
/// also mount at /tmp), the fenced view of it, and another process's
/// terminal (a pty whose slave is a `sleep`'s stdin, outside the session).
struct Box_ {
    root: PathBuf,
    view: FenceView,
    tmp: PathBuf,
    sib: String,
    owner: std::process::Child,
    _sib_master: OwnedFd,
}

impl Box_ {
    fn new() -> Box_ {
        landlock_abi().expect("this kernel has Landlock");
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-terminal-fence-tests");
        let root = base.join(format!("t-{}", uuid::Uuid::new_v4().simple()));
        let (home, tmp) = (root.join("home"), root.join("tmp"));
        let (k2, ws) = (home.join(".k2"), home.join("ws/A"));
        for d in [&ws, &tmp, &k2.join("bin")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let env = BTreeMap::new();
        let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, env: &env, own_secrets: None, launchers: &[] };
        let mut view = default_view_in(&i, &[]).expect("the view");
        // The session's program is this test binary: its folder read-only
        // (in a release, the harness is under a toolchain rule).
        view.ro.push(canon(std::env::current_exe().unwrap().parent().unwrap()).to_string_lossy().into_owned());
        let (sm, ss) = openpty().expect("another process's pty");
        let sib = name_of(&ss);
        let owner = std::process::Command::new("sleep").arg("300").stdin(std::process::Stdio::from(std::fs::File::from(ss))).stdout(std::process::Stdio::null()).spawn().expect("the owner process");
        Box_ { root, view, tmp: canon(&tmp), sib, owner, _sib_master: sm }
    }

    fn spec(&self, terminals: Option<crate::agent_terminals::Mode>, block: bool) -> ExecSpec {
        let mut spec = ExecSpec { v: 1, cgroup: None, wait_cgroup: None, fence: Some(self.view.clone()), unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: terminals.map(crate::agent_terminals::TerminalsSpec::new) };
        if block {
            spec.sockblock = crate::agent_sockblock::spec_for(self.tmp.parent().unwrap(), &self.tmp, None);
            assert!(spec.sockblock.is_some(), "the socket block is on by default");
        }
        spec
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        vec![(SIB_ENV, self.sib.clone()), (OWNER_ENV, self.owner.id().to_string())]
    }
}

impl Drop for Box_ {
    fn drop(&mut self) {
        let _ = self.owner.kill();
        let _ = self.owner.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn checks(test: &str, b: &Box_, mode: Option<crate::agent_terminals::Mode>, block: bool) -> (BTreeMap<String, String>, String) {
    let s = Session::start(test, &b.spec(mode, block), "checks", &b.env());
    s.wait_for("K2T done=1", Duration::from_secs(60));
    let v = s.values();
    let (code, text) = s.finish();
    assert_eq!(code, 0, "the session's program exits 0; it said:\n{text}");
    (v, text)
}

fn is(v: &BTreeMap<String, String>, k: &str) -> String {
    v.get(k).cloned().unwrap_or_else(|| panic!("no {k} in {v:?}"))
}

const T_SHARED: &str = "agent_fence::terminal_tests::a_shared_mode_session_opens_only_its_own_terminal";
const T_SPEC: &str = "agent_fence::terminal_tests::a_spec_naming_a_path_is_refused_before_anything_runs";

/// Shared mode (where there is no scope with the device rule): its own
/// terminal by fd, by name and as /dev/tty; another process's terminal by
/// neither name nor /proc; no terminals of its own. The bite: the same
/// session without the terminals part (as before) opens the other
/// terminal for reading and writing.
#[test]
#[ignore = "real kernel: Linux with Landlock"]
fn a_shared_mode_session_opens_only_its_own_terminal() {
    child_entry();
    let b = Box_::new();
    for block in [false, true] {
        let (v, text) = checks(T_SHARED, &b, Some(crate::agent_terminals::Mode::Shared), block);
        let what = if block { "with the socket block" } else { "alone" };
        assert_eq!(is(&v, "sib_read"), "errno-13", "{what}: {text}");
        assert_eq!(is(&v, "sib_write"), "errno-13", "{what}: {text}");
        assert_ne!(is(&v, "proc_fd"), "ok", "{what}: {text}");
        assert_eq!(is(&v, "own_open"), "ok", "{what}: {text}");
        assert_eq!(is(&v, "dev_tty"), "ok", "{what}: {text}");
        assert_ne!(is(&v, "nested_openpty"), "ok", "{what}: no terminals of its own: {text}");
    }
    // The bite: as before (no terminals part), the other terminal opens.
    let (v, text) = checks(T_SHARED, &b, None, false);
    assert_eq!(is(&v, "sib_read"), "ok", "the bite: {text}");
    assert_eq!(is(&v, "sib_write"), "ok", "the bite: {text}");
}

/// Run one shell command in a fenced session and print what it said (for
/// checking third-party tools inside a fence: harness sandboxes, pty
/// libraries). `K2_TEST_TERMINAL_CMD` is the command (`sh -c`, started in
/// the session's workspace, `$K2_TEST_TERMINAL_WS`); `K2_TEST_TERMINAL_MODE`
/// is `shared` or `none` (no terminals part). Prints `K2T
/// exit=<code>` last; the test itself only fails when the session couldn't
/// be run.
#[test]
#[ignore = "real kernel: Linux with Landlock; a command to run in K2_TEST_TERMINAL_CMD"]
fn a_command_in_a_fenced_session() {
    child_entry();
    let cmd = std::env::var("K2_TEST_TERMINAL_CMD").expect("K2_TEST_TERMINAL_CMD: the command to run");
    let mode = match std::env::var("K2_TEST_TERMINAL_MODE").expect("K2_TEST_TERMINAL_MODE: shared or none").as_str() {
        "shared" => Some(crate::agent_terminals::Mode::Shared),
        "none" => None,
        m => panic!("K2_TEST_TERMINAL_MODE={m}: shared or none (the device mode needs root: agent_fence::device_tests)"),
    };
    let b = Box_::new();
    let ws = b.view.required[0].clone();
    let script = format!("cd {ws} && {cmd}; echo; echo \"K2T exit=$?\"");
    let mut spec = b.spec(mode, false);
    spec.fence.as_mut().unwrap().rw.push(b.tmp.to_string_lossy().into_owned());
    // The tools under test (their folders, read-only): `K2_TEST_TERMINAL_RO`, colon-separated.
    for d in std::env::var("K2_TEST_TERMINAL_RO").unwrap_or_default().split(':').filter(|d| !d.is_empty()) {
        spec.fence.as_mut().unwrap().ro.push(canon(Path::new(d)).to_string_lossy().into_owned());
    }
    let s = Session::start_program("agent_fence::terminal_tests::a_command_in_a_fenced_session", &spec, &["/bin/sh", "-c", &script], &[("K2_TEST_TERMINAL_WS", ws.clone()), ("TMPDIR", b.tmp.to_string_lossy().into_owned())]);
    s.wait_for("K2T exit=", Duration::from_secs(600));
    let (_code, text) = s.finish();
    println!("==== the session said ({:?}):\n{text}\n====", std::env::var("K2_TEST_TERMINAL_MODE").unwrap());
}

/// The spec is read whole before anything runs: a terminals part naming a
/// mount target, a device or options, any unknown field, or the device
/// mode without a scope, is refused, and nothing ran (no namespace either).
#[test]
#[ignore = "real kernel: Linux with Landlock"]
fn a_spec_naming_a_path_is_refused_before_anything_runs() {
    if std::env::var("K2_TEST_TERMINAL_SPEC").is_ok() {
        let before = std::fs::read_link("/proc/self/ns/user").unwrap();
        let args: Vec<std::ffi::OsString> = vec!["k2-test-helper".into(), ARG.into(), "--".into(), "/bin/true".into()];
        let code = run_from_args(&args);
        let after = std::fs::read_link("/proc/self/ns/user").unwrap();
        println!("K2T code={code} same_ns={}", before == after);
        std::process::exit(0);
    }
    let b = Box_::new();
    let good = serde_json::to_value(b.spec(Some(crate::agent_terminals::Mode::Shared), false)).unwrap();
    let mut bad = Vec::new();
    for (k, v) in [("target", "/etc"), ("device", "/dev/sda"), ("options", "newinstance,gid=0"), ("source", "/dev/pts")] {
        let mut s = good.clone();
        s["terminals"][k] = serde_json::json!(v);
        bad.push(s);
    }
    let mut s = good.clone();
    s["mount"] = serde_json::json!("/etc");
    bad.push(s);
    let mut s = good.clone();
    s["terminals"]["mode"] = serde_json::json!("/dev/pts");
    bad.push(s);
    // The device mode without a scope the root helper places.
    let mut s = good.clone();
    s["terminals"]["mode"] = serde_json::json!("device");
    bad.push(s);
    for spec in bad {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", T_SPEC, "--ignored", "--nocapture", "--test-threads=1"])
            .env("K2_TEST_TERMINAL_SPEC", "1")
            .env(ENV_SPEC, spec.to_string())
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(text.contains(&format!("K2T code={EXIT_REFUSED} same_ns=true")), "refused, no namespace made, for {spec}: {text}");
        assert!(text.contains("refused to start this terminal"), "{text}");
    }
}
