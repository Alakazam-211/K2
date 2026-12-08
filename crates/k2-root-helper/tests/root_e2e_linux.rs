//! sudo for agents (protocol 25) on a real kernel, as real root, on a
//! THROWAWAY Linux box: `scripts/ci/sudo-root-e2e.sh <ssh-host>` builds
//! this on K2 Compute and runs it there once:
//!
//!   sudo env K2_SUDO_ROOT_E2E=1 root_e2e_linux --ignored --test-threads=1 --nocapture
//!
//! What it proves, for real:
//! - `RealExec::run_root`: a `systemd-run` scope, an environment that is
//!   exactly the request's, a timeout that kills the whole scope (a
//!   background child included), and `exec stop`;
//! - the working folder: the command starts in the checked folder (`pwd`
//!   is it); a folder that is a link, or is swapped for one after the
//!   check, or a real folder renamed onto the checked path (its device and
//!   inode aren't the checked ones), is refused and nothing runs;
//! - a timeout or a stop: SIGTERM first (a command that traps it writes a
//!   marker and keeps going), then SIGKILL for the whole scope (a child
//!   that ignores SIGTERM included): both gone, the scope inactive;
//! - `login status` through `sudo -n -l -U <user>` as root: the user's own
//!   NOPASSWD rule and a `%group` NOPASSWD rule both read as on (set
//!   outside K5), and the group rule only through sudo itself;
//! - the sudoers writer with the real `visudo`: a good rule lands 0440
//!   root:root, a bad one leaves no file, `visudo -c` stays clean;
//! - the real `chpasswd` on a throwaway user this test creates;
//! - no_new_privs: a process with `PR_SET_NO_NEW_PRIVS` can't `sudo -n
//!   true` even where a NOPASSWD:ALL rule for its user is in place (and
//!   the same process without it can: the rule is live).
//!
//! Safety (binding): every name it creates is unique to this run and
//! recorded before it is made (`k2e2e-<run>-…` in /etc/sudoers.d, user
//! `k2e2e<run>` with its uid, group `k2e2eg<run>` with its gid, folders,
//! links and markers `/tmp/k2e2e-<run>-…`, scopes `k2-root-run-rr_<run>…`).
//! Cleanup removes exactly those recorded names (the user only when its uid
//! still matches, the group only when its gid does), never by glob. Every
//! file already in /etc/sudoers.d, /etc/sudoers, /etc/passwd, /etc/group,
//! /etc/shadow and /etc/gshadow is hashed before and after and must be
//! byte-identical.
//! A failed cleanup or check fails the test. It refuses a box that runs
//! k2-node or has a provisioned K2 daemon, with no override.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use k2_root_helper::ctx::{Ctx, Exec, RealExec, RootRun};
use k2_root_proto::login::{self as lg, OnOff};
use k2_root_proto::paths::{DAEMON_TOML, SYSTEMCTL};
use k2_root_proto::rootexec as rx;
use sha2::{Digest, Sha256};

const ENV_GATE: &str = "K2_SUDO_ROOT_E2E";

/// Everything this run creates, recorded before it is created.
#[derive(Default)]
struct Made {
    files: Vec<String>,
    user: Option<String>,
    uid: Option<u32>,
    group: Option<String>,
    gid: Option<u32>,
    units: Vec<String>,
    markers: Vec<String>,
    /// Symlinks this run made (removed only while they are links).
    links: Vec<String>,
    /// Folders this run made (removed only while they are empty folders).
    dirs: Vec<String>,
}

/// The account files a user and a group touch: byte-identical after.
const ACCOUNT_FILES: &[&str] = &["/etc/passwd", "/etc/group", "/etc/shadow", "/etc/gshadow"];

fn sh(prog: &str, args: &[&str]) -> std::process::Output {
    Command::new(prog).args(args).output().unwrap_or_else(|e| panic!("{prog}: {e}"))
}

fn sha(path: &std::path::Path) -> String {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect()
}

/// /etc/sudoers and every entry of /etc/sudoers.d (regular files hashed;
/// anything else noted by kind).
fn snapshot() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("/etc/sudoers".into(), sha(std::path::Path::new("/etc/sudoers")));
    for f in ACCOUNT_FILES {
        m.insert(f.to_string(), sha(std::path::Path::new(f)));
    }
    for e in std::fs::read_dir(lg::SUDOERS_D).expect("read /etc/sudoers.d") {
        let e = e.expect("entry");
        let p = e.path();
        let ft = e.file_type().expect("file type");
        let v = if ft.is_file() { sha(&p) } else { format!("{ft:?}") };
        m.insert(p.to_string_lossy().into_owned(), v);
    }
    m
}

fn run_id() -> String {
    let mut b = [0u8; 4];
    use std::io::Read;
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).expect("urandom");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn preflight() {
    assert_eq!(std::env::var(ENV_GATE).as_deref(), Ok("1"), "set {ENV_GATE}=1: this test makes a real user, sudoers files and scopes");
    // SAFETY: geteuid has no preconditions.
    assert_eq!(unsafe { libc::geteuid() }, 0, "run as root (sudo env {ENV_GATE}=1 …)");
    // Never a compute node or a box with a K2 daemon (its root helper's
    // state and sudoers are not ours to touch). No override.
    for p in ["/usr/local/bin/k2-node", "/usr/bin/k2-node", DAEMON_TOML] {
        assert!(!std::path::Path::new(p).exists(), "refused: {p} exists: this is a compute node or a provisioned server, not a throwaway box");
    }
    for p in [
        k2_root_proto::paths::VISUDO,
        lg::CHPASSWD,
        "/usr/bin/sudo",
        "/usr/bin/systemd-run",
        "/usr/sbin/useradd",
        "/usr/sbin/userdel",
        "/usr/sbin/groupadd",
        "/usr/sbin/groupdel",
        "/usr/sbin/usermod",
        "/usr/bin/pwd",
    ] {
        assert!(std::path::Path::new(p).exists(), "{p} is missing on this box");
    }
}

/// The uid /etc/passwd gives `name` now.
fn uid_of(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string("/etc/passwd").expect("read /etc/passwd");
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.first() == Some(&name)).then(|| f.get(2).and_then(|u| u.parse().ok())).flatten()
    })
}

/// The gid /etc/group gives `name` now.
fn gid_of(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string("/etc/group").expect("read /etc/group");
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.first() == Some(&name)).then(|| f.get(2).and_then(|g| g.parse().ok())).flatten()
    })
}

fn cleanup(ctx: &Ctx, made: &Made) -> Vec<String> {
    let mut problems = Vec::new();
    for u in &made.units {
        // Gone already in a passing run; a kill of a unit that isn't loaded fails harmlessly.
        let _ = sh(SYSTEMCTL, &["kill", "--signal=KILL", "--", u]);
    }
    for m in &made.markers {
        let p = std::path::Path::new(m);
        if p.exists() {
            if let Err(e) = std::fs::remove_file(p) {
                problems.push(format!("remove {m}: {e}"));
            }
        }
    }
    for f in &made.files {
        let p = std::path::Path::new(f);
        match std::fs::symlink_metadata(p) {
            Ok(md) if md.file_type().is_file() => {
                if let Err(e) = std::fs::remove_file(p) {
                    problems.push(format!("remove {f}: {e}"));
                }
            }
            Ok(_) => problems.push(format!("{f} is not a regular file: left in place")),
            Err(_) => {}
        }
    }
    for l in &made.links {
        let p = std::path::Path::new(l);
        match std::fs::symlink_metadata(p) {
            Ok(md) if md.file_type().is_symlink() => {
                if let Err(e) = std::fs::remove_file(p) {
                    problems.push(format!("remove link {l}: {e}"));
                }
            }
            // A name recorded both ways (the swap: a folder, then a link in
            // its place) that is still the folder goes in the folder pass.
            Ok(md) if md.file_type().is_dir() && made.dirs.contains(l) => {}
            Ok(_) => problems.push(format!("{l} is not a link: left in place")),
            Err(_) => {}
        }
    }
    // Deepest first; only an empty real folder (remove_dir never recurses).
    for d in made.dirs.iter().rev() {
        let p = std::path::Path::new(d);
        match std::fs::symlink_metadata(p) {
            Ok(md) if md.file_type().is_dir() => {
                if let Err(e) = std::fs::remove_dir(p) {
                    problems.push(format!("remove folder {d}: {e}"));
                }
            }
            Ok(_) => problems.push(format!("{d} is not a folder: left in place")),
            Err(_) => {}
        }
    }
    if let (Some(user), Some(uid)) = (&made.user, made.uid) {
        match uid_of(user) {
            Some(now) if now == uid => {
                let o = sh("/usr/sbin/userdel", &[user]);
                if !o.status.success() {
                    problems.push(format!("userdel {user}: {}", String::from_utf8_lossy(&o.stderr)));
                }
            }
            Some(now) => problems.push(format!("user {user} has uid {now}, not the recorded {uid}: left in place")),
            None => {}
        }
    } else if let Some(user) = &made.user {
        if uid_of(user).is_some() {
            problems.push(format!("user {user} exists but its uid was never recorded: left in place"));
        }
    }
    // The group after the user (a member never blocks groupdel, but its
    // user goes first anyway), only while its gid is the recorded one.
    if let (Some(group), Some(gid)) = (&made.group, made.gid) {
        match gid_of(group) {
            Some(now) if now == gid => {
                let o = sh("/usr/sbin/groupdel", &[group]);
                if !o.status.success() {
                    problems.push(format!("groupdel {group}: {}", String::from_utf8_lossy(&o.stderr)));
                }
            }
            Some(now) => problems.push(format!("group {group} has gid {now}, not the recorded {gid}: left in place")),
            None => {}
        }
    } else if let Some(group) = &made.group {
        if gid_of(group).is_some() {
            problems.push(format!("group {group} exists but its gid was never recorded: left in place"));
        }
    }
    if let Some(ctx_err) = check_visudo(ctx) {
        problems.push(ctx_err);
    }
    problems
}

fn check_visudo(_ctx: &Ctx) -> Option<String> {
    let o = sh(k2_root_proto::paths::VISUDO, &["-c", "-q"]);
    (!o.status.success()).then(|| format!("visudo -c after the run: {}", String::from_utf8_lossy(&o.stderr)))
}

fn proc_with_arg(arg: &str) -> bool {
    std::fs::read_dir("/proc").expect("/proc").flatten().any(|e| {
        std::fs::read(e.path().join("cmdline")).is_ok_and(|c| c.split(|b| *b == 0).any(|w| w == arg.as_bytes()))
    })
}

/// A folder's device and inode now (links followed), as the daemon's check
/// reads it; `(0, 0)` when it isn't there.
fn ident(p: &str) -> (u64, u64) {
    std::fs::metadata(p).map(|m| (m.dev(), m.ino())).unwrap_or((0, 0))
}

/// Run in `cwd`, the folder as the daemon checked it now.
fn at(r: &mut RootRun, cwd: &str) {
    r.cwd = cwd.to_string();
    (r.cwd_dev, r.cwd_ino) = ident(cwd);
}

fn root_run(unit: &str, argv: &[&str], timeout: Duration) -> RootRun {
    RootRun {
        unit: unit.to_string(),
        argv: argv.iter().map(|s| s.to_string()).collect(),
        env: rx::base_env().into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        cwd: "/".into(),
        cwd_dev: ident("/").0,
        cwd_ino: ident("/").1,
        stdin: Vec::new(),
        timeout,
    }
}

fn unit_active(unit: &str) -> bool {
    sh(SYSTEMCTL, &["is-active", "--quiet", unit]).status.success()
}

fn steps(ctx: &Ctx, made: &Mutex<Made>, rid: &str) {
    let unit_of = |n: u8| format!("{}rr_{rid}0000000{n:x}.scope", rx::SCOPE_PREFIX);
    let record_unit = |u: &str| made.lock().unwrap().units.push(u.to_string());

    // ── RealExec::run_root ──────────────────────────────────────────────
    eprintln!("== run_root: env, stdin, exit");
    let u1 = unit_of(1);
    record_unit(&u1);
    let mut r = root_run(&u1, &["/usr/bin/env"], Duration::from_secs(60));
    r.env.push(("K2E2E_WORD".into(), format!("v{rid}")));
    let out = RealExec.run_root(&r).expect("run_root env");
    assert_eq!(out.status, Some(0), "{out:?}");
    // systemd-run --scope adds one variable of its own, INVOCATION_ID (the
    // scope's 32-hex invocation id; first seen on a test host, 12-08). It is
    // systemd's, never the caller's: checked for shape, then set aside.
    let lines: Vec<String> = out.stdout.head.lines().map(str::to_string).collect();
    let (ids, mut got): (Vec<String>, Vec<String>) = lines.into_iter().partition(|l| l.starts_with("INVOCATION_ID="));
    assert!(ids.len() <= 1, "one INVOCATION_ID at most: {ids:?}");
    for id in &ids {
        let v = &id["INVOCATION_ID=".len()..];
        assert!(v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()), "INVOCATION_ID is systemd's 32-hex id: {id}");
    }
    let mut want: Vec<String> = r.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    got.sort();
    want.sort();
    assert_eq!(got, want, "the command's environment is exactly the request's");
    let u2 = unit_of(2);
    record_unit(&u2);
    let mut r = root_run(&u2, &["/usr/bin/sh", "-c", "cat; echo err >&2; exit 7"], Duration::from_secs(60));
    r.stdin = b"line from stdin\n".to_vec();
    let out = RealExec.run_root(&r).expect("run_root stdin");
    assert_eq!((out.status, out.stdout.head.as_str(), out.stderr.head.as_str()), (Some(7), "line from stdin\n", "err\n"));

    eprintln!("== run_root: the timeout kills the whole scope");
    let u3 = unit_of(3);
    record_unit(&u3);
    let marker_secs = format!("{}", 30_000 + u32::from_str_radix(&rid[..4], 16).unwrap_or(0));
    let script = format!("sleep {marker_secs} & sleep {marker_secs}; wait");
    let out = RealExec.run_root(&root_run(&u3, &["/usr/bin/sh", "-c", &script], Duration::from_secs(2))).expect("run_root timeout");
    assert!(out.timed_out && out.status.is_none(), "{out:?}");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!unit_active(&u3), "the scope is gone");
    assert!(!proc_with_arg(&marker_secs), "the background child went with the scope");

    eprintln!("== exec stop: kills the scope, marks the run stopped");
    let u4 = unit_of(4);
    record_unit(&u4);
    let id4 = u4.trim_start_matches(rx::SCOPE_PREFIX).trim_end_matches(".scope").to_string();
    made.lock().unwrap().markers.push(format!("/run/k2-root-helper.exec-{id4}.stopped"));
    let r4 = root_run(&u4, &["/usr/bin/sleep", &marker_secs], Duration::from_secs(120));
    let th = std::thread::spawn(move || RealExec.run_root(&r4));
    let mut waited = 0;
    while !unit_active(&u4) && waited < 100 {
        std::thread::sleep(Duration::from_millis(100));
        waited += 1;
    }
    assert!(unit_active(&u4), "the scope started");
    let v = k2_root_helper::root_exec::stop(ctx, &id4).expect("stop");
    assert_eq!(v["running"], true, "{v}");
    let out = th.join().expect("thread").expect("run_root stop");
    assert!(out.status.is_none() && !out.timed_out, "killed, not timed out: {out:?}");
    assert!(k2_root_helper::root_exec::take_stop_marker(ctx, &id4), "the run sees the stop");
    assert!(!proc_with_arg(&marker_secs));
    let unknown = format!("rr_{rid}000000ff");
    made.lock().unwrap().markers.push(format!("/run/k2-root-helper.exec-{unknown}.stopped"));
    let v = k2_root_helper::root_exec::stop(ctx, &unknown).expect("stop unknown");
    assert_eq!(v["running"], false, "{v}");

    let record_dir = |d: &str| made.lock().unwrap().dirs.push(d.to_string());
    let record_link = |l: &str| made.lock().unwrap().links.push(l.to_string());
    let record_marker = |m: &str| made.lock().unwrap().markers.push(m.to_string());

    // ── the working folder ──────────────────────────────────────────────
    eprintln!("== run_root: the command starts in the checked folder; a link is refused");
    let dir = format!("/tmp/k2e2e-{rid}-cwd");
    record_dir(&dir);
    std::fs::create_dir(&dir).expect("make the folder");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("0755");
    let md = std::fs::metadata(&dir).expect("folder");
    assert_eq!((md.uid(), md.mode() & 0o7777), (0, 0o755), "root's 0755");
    let u5 = unit_of(5);
    record_unit(&u5);
    let mut r = root_run(&u5, &["/usr/bin/pwd"], Duration::from_secs(60));
    at(&mut r, &dir);
    let out = RealExec.run_root(&r).expect("run in the folder");
    assert_eq!((out.status, out.stdout.head.as_str()), (Some(0), format!("{dir}\n").as_str()), "{out:?}");
    // A folder that is a link: refused, nothing runs.
    let touched = format!("{dir}/touched-{rid}");
    record_marker(&touched);
    let link = format!("/tmp/k2e2e-{rid}-link");
    record_link(&link);
    std::os::unix::fs::symlink(&dir, &link).expect("link");
    let u6 = unit_of(6);
    record_unit(&u6);
    let mut r = root_run(&u6, &["/usr/bin/touch", &touched], Duration::from_secs(60));
    at(&mut r, &link);
    assert!(RealExec.run_root(&r).is_err(), "a folder that is a link is refused");
    assert!(!unit_active(&u6) && !std::path::Path::new(&touched).exists(), "nothing ran");
    // The helper's own check answers bad_cwd before anything (the nonce
    // included) is spent.
    let now = (ctx.now)();
    let req = rx::RunRequest {
        v: rx::WIRE_V,
        id: format!("rr_{rid}000000b0"),
        argv: vec!["/usr/bin/touch".into(), touched.clone()],
        cwd: link.clone(),
        cwd_dev: ident(&link).0,
        cwd_ino: ident(&link).1,
        env: vec![],
        stdin: String::new(),
        timeout_secs: 60,
        workspace: format!("e2e-{rid}"),
        nonce: format!("{rid}{rid}{rid}{rid}"),
        issued_at: now,
        expires_at: now + 300,
        approval: rx::Approval::Card,
        approval_ref: "pr_e2e".into(),
    };
    let body = serde_json::to_vec(&req).expect("json");
    let e = k2_root_helper::root_exec::run(ctx, &rx::ExecVerb::Run, &body).expect_err("bad_cwd");
    assert_eq!(e.msg, rx::BAD_CWD, "{e:?}");
    assert!(!std::path::Path::new(&touched).exists(), "nothing ran");
    // Checked, then swapped for a link before the run opens it: refused.
    let swap = format!("/tmp/k2e2e-{rid}-swap");
    let moved = format!("/tmp/k2e2e-{rid}-swap-real");
    record_dir(&swap);
    record_dir(&moved);
    record_link(&swap);
    std::fs::create_dir(&swap).expect("make the folder");
    assert!(ctx.dir(&swap).is_ok(), "it passes the check");
    std::fs::rename(&swap, &moved).expect("move it away");
    std::os::unix::fs::symlink(&dir, &swap).expect("a link in its place");
    let u7 = unit_of(7);
    record_unit(&u7);
    let mut r = root_run(&u7, &["/usr/bin/touch", &touched], Duration::from_secs(60));
    at(&mut r, &swap);
    assert!(RealExec.run_root(&r).is_err(), "a folder swapped for a link after the check is refused");
    assert!(!unit_active(&u7) && !std::path::Path::new(&touched).exists(), "nothing ran");
    // Checked, then a fenced-style folder renamed onto the path (a real
    // folder, no link anywhere): the open folder isn't the checked one, so
    // it is refused, by the run itself and by the helper, and nothing runs.
    let checked = format!("/tmp/k2e2e-{rid}-checked");
    let checked_was = format!("/tmp/k2e2e-{rid}-checked-was");
    let fenced = format!("/tmp/k2e2e-{rid}-fenced");
    record_dir(&checked);
    record_dir(&checked_was);
    record_dir(&fenced);
    std::fs::create_dir(&checked).expect("make the checked folder");
    std::fs::create_dir(&fenced).expect("make the fenced-style folder");
    let (cdev, cino) = ident(&checked);
    assert!(ctx.dir(&checked).is_ok(), "it passes the check");
    std::fs::rename(&checked, &checked_was).expect("move the checked folder away");
    std::fs::rename(&fenced, &checked).expect("rename the fenced-style folder onto the path");
    let u13 = unit_of(13);
    record_unit(&u13);
    let mut r = root_run(&u13, &["/usr/bin/touch", &touched], Duration::from_secs(60));
    r.cwd = checked.clone();
    (r.cwd_dev, r.cwd_ino) = (cdev, cino);
    assert!(RealExec.run_root(&r).is_err(), "a folder renamed onto the checked path is refused");
    assert!(!unit_active(&u13) && !std::path::Path::new(&touched).exists(), "nothing ran");
    let mut req2 = req.clone();
    req2.id = format!("rr_{rid}000000b1");
    req2.nonce = format!("{rid}{rid}{rid}0000000b");
    req2.cwd = checked.clone();
    (req2.cwd_dev, req2.cwd_ino) = (cdev, cino);
    let body = serde_json::to_vec(&req2).expect("json");
    let e = k2_root_helper::root_exec::run(ctx, &rx::ExecVerb::Run, &body).expect_err("bad_cwd");
    assert_eq!(e.msg, rx::BAD_CWD, "{e:?}");
    assert!(!std::path::Path::new(&touched).exists(), "nothing ran");
    // By design a folder the agent can write is fine (its workspace usually
    // is): the command starts in the folder opened without a link, so a
    // swap after the open can't move it.
    let open = format!("/tmp/k2e2e-{rid}-open");
    record_dir(&open);
    std::fs::create_dir(&open).expect("make the folder");
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).expect("0777");
    let u12 = unit_of(12);
    record_unit(&u12);
    let mut r = root_run(&u12, &["/usr/bin/pwd"], Duration::from_secs(60));
    at(&mut r, &open);
    let out = RealExec.run_root(&r).expect("run in a writable folder");
    assert_eq!(out.stdout.head, format!("{open}\n"), "{out:?}");

    // ── SIGTERM first, then SIGKILL for the whole scope ─────────────────
    eprintln!("== timeout and stop: SIGTERM first (trapped: a marker), then SIGKILL for what is left");
    let base = 40_000 + u32::from_str_radix(&rid[..4], 16).unwrap_or(0);
    let term_script = |marker: &str, ign: &str| {
        format!("trap 'echo term > {marker}' TERM; (trap '' TERM; exec /usr/bin/sleep {ign}) & while :; do /usr/bin/sleep 1; done")
    };
    let (m8, ign8) = (format!("{dir}/term-timeout-{rid}"), format!("{}", base + 1));
    record_marker(&m8);
    let u8_ = unit_of(8);
    record_unit(&u8_);
    let script8 = term_script(&m8, &ign8);
    let out = RealExec.run_root(&root_run(&u8_, &["/usr/bin/sh", "-c", &script8], Duration::from_secs(2))).expect("run_root timeout");
    assert!(out.timed_out && out.status.is_none(), "{out:?}");
    assert!(out.millis >= 2_000 + (rx::STOP_GRACE_SECS - 1) * 1_000, "SIGTERM, then the grace while the trap kept it alive: {} ms", out.millis);
    assert_eq!(std::fs::read_to_string(&m8).expect("the TERM trap ran").trim(), "term");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!unit_active(&u8_), "the scope is gone");
    assert!(!proc_with_arg(&ign8), "the child that ignored SIGTERM went with SIGKILL");
    let (m9, ign9) = (format!("{dir}/term-stop-{rid}"), format!("{}", base + 2));
    record_marker(&m9);
    let u9 = unit_of(9);
    record_unit(&u9);
    let id9 = u9.trim_start_matches(rx::SCOPE_PREFIX).trim_end_matches(".scope").to_string();
    record_marker(&format!("/run/k2-root-helper.exec-{id9}.stopped"));
    let script9 = term_script(&m9, &ign9);
    let r9 = root_run(&u9, &["/usr/bin/sh", "-c", &script9], Duration::from_secs(120));
    let th = std::thread::spawn(move || RealExec.run_root(&r9));
    let mut waited = 0;
    while !(unit_active(&u9) && proc_with_arg(&ign9)) && waited < 100 {
        std::thread::sleep(Duration::from_millis(100));
        waited += 1;
    }
    assert!(proc_with_arg(&ign9), "the scope and its child started");
    std::thread::sleep(Duration::from_millis(300));
    let v = k2_root_helper::root_exec::stop(ctx, &id9).expect("stop");
    assert_eq!(v["running"], true, "{v}");
    let out = th.join().expect("thread").expect("run_root stop");
    assert!(out.status.is_none() && !out.timed_out, "stopped, not timed out: {out:?}");
    assert!(k2_root_helper::root_exec::take_stop_marker(ctx, &id9), "the run sees the stop");
    assert_eq!(std::fs::read_to_string(&m9).expect("the TERM trap ran").trim(), "term");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!unit_active(&u9), "the scope is gone");
    assert!(!proc_with_arg(&ign9), "the child that ignored SIGTERM went with SIGKILL");

    // ── a throwaway user, chpasswd ──────────────────────────────────────
    eprintln!("== chpasswd on a throwaway user");
    let user = format!("k2e2e{rid}");
    assert!(uid_of(&user).is_none(), "{user} already exists: refusing to touch it");
    made.lock().unwrap().user = Some(user.clone());
    let o = sh("/usr/sbin/useradd", &["-M", "-N", "-g", "nogroup", "-s", "/usr/sbin/nologin", &user]);
    assert!(o.status.success(), "useradd: {}", String::from_utf8_lossy(&o.stderr));
    let uid = uid_of(&user).expect("the new user's uid");
    made.lock().unwrap().uid = Some(uid);
    let pw = format!("E2e{rid}{rid}Pass");
    let v = k2_root_helper::login::set_password(ctx, &user, format!("{pw}\n").as_bytes()).expect("set_password");
    assert_eq!(v["passwordSet"], true);
    let o = sh("/usr/bin/passwd", &["-S", &user]);
    assert_eq!(String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1), Some("P"), "passwd -S: {}", String::from_utf8_lossy(&o.stdout));
    let st = k2_root_helper::login::status(ctx, &user).expect("status");
    assert_eq!((st.sudo_l_nopasswd_all, word(&st)), (Some(false), "off"), "no rule yet: {st:?}");

    // ── the real visudo path ────────────────────────────────────────────
    eprintln!("== sudoers: a good rule, a bad rule, visudo -c");
    // The names sort as K5's own do (the password rule before the
    // no-password one, `login::ORDER_OK`), so the no-password rule wins
    // below while both are in place, as on a real server.
    let owner = format!("{}/k2e2e-{rid}-0-owner", lg::SUDOERS_D);
    let nopw = format!("{}/k2e2e-{rid}-1-nopasswd", lg::SUDOERS_D);
    let bad = format!("{}/k2e2e-{rid}-bad", lg::SUDOERS_D);
    made.lock().unwrap().files.extend([owner.clone(), nopw.clone(), bad.clone()]);
    assert!(k2_root_helper::login::set_file(ctx, &owner, OnOff::On, &lg::owner_rule(&user)).expect("owner rule"));
    let md = std::fs::metadata(&owner).expect("owner rule written");
    assert_eq!((md.permissions().mode() & 0o7777, md.uid(), md.gid()), (0o440, 0, 0));
    assert_eq!(std::fs::read_to_string(&owner).expect("read"), lg::owner_rule(&user));
    let r = k2_root_helper::login::set_file(ctx, &bad, OnOff::On, "this is not sudoers syntax (\n");
    assert!(r.is_err(), "visudo refuses it");
    assert!(!std::path::Path::new(&bad).exists(), "no file");
    let leftovers: Vec<String> = std::fs::read_dir(lg::SUDOERS_D)
        .expect("read")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&format!(".k2e2e-{rid}")))
        .collect();
    assert!(leftovers.is_empty(), "no temp files: {leftovers:?}");
    assert!(check_visudo(ctx).is_none(), "visudo -c is clean");

    // ── no_new_privs beats a live NOPASSWD rule ─────────────────────────
    eprintln!("== no_new_privs: sudo -n true fails under NNP, works without");
    assert!(k2_root_helper::login::set_file(ctx, &nopw, OnOff::On, &lg::nopasswd_rule(&user)).expect("nopasswd rule"));
    let gid = std::fs::read_to_string("/etc/passwd")
        .expect("passwd")
        .lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.first() == Some(&user.as_str())).then(|| f.get(3).and_then(|g| g.parse::<u32>().ok())).flatten()
        })
        .expect("gid");
    let as_user = |nnp: bool| {
        let mut c = Command::new("/usr/bin/sudo");
        c.args(["-n", "/usr/bin/true"]).env_clear().env("PATH", "/usr/bin:/bin").current_dir("/");
        // SAFETY: only async-signal-safe libc calls between fork and exec.
        unsafe {
            c.pre_exec(move || {
                if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if nnp && libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        c.output().expect("run sudo as the throwaway user")
    };
    let free = as_user(false);
    assert!(free.status.success(), "control: the NOPASSWD rule is live: {}", String::from_utf8_lossy(&free.stderr));
    let fenced = as_user(true);
    eprintln!("   under NNP sudo said: {}", String::from_utf8_lossy(&fenced.stderr).trim());
    assert!(!fenced.status.success(), "no_new_privs must stop sudo even with NOPASSWD:ALL");

    // ── login status: what sudo itself says (sudo -n -l -U, as root) ────
    eprintln!("== login status: the user's own NOPASSWD rule reads as on (set outside K5)");
    let st = k2_root_helper::login::status(ctx, &user).expect("status");
    assert_eq!((st.sudo_l_nopasswd_all, word(&st)), (Some(true), "on-outside"), "{st:?}");
    assert!(st.nopasswd_outside.contains(&nopw), "the file is named too: {st:?}");

    // ── off removes only the named file ─────────────────────────────────
    assert!(k2_root_helper::login::set_file(ctx, &nopw, OnOff::Off, "").expect("off"));
    assert!(!std::path::Path::new(&nopw).exists());
    assert!(std::path::Path::new(&owner).exists(), "the other file stays");
    let st = k2_root_helper::login::status(ctx, &user).expect("status");
    assert_eq!((st.sudo_l_nopasswd_all, word(&st)), (Some(false), "off"), "only the password rule now: {st:?}");

    // ── a %group NOPASSWD rule: only sudo itself shows it ───────────────
    eprintln!("== login status: a %group NOPASSWD rule reads as on (set outside K5), through sudo -l");
    let group = format!("k2e2eg{rid}");
    assert!(gid_of(&group).is_none(), "{group} already exists: refusing to touch it");
    made.lock().unwrap().group = Some(group.clone());
    let o = sh("/usr/sbin/groupadd", &[&group]);
    assert!(o.status.success(), "groupadd: {}", String::from_utf8_lossy(&o.stderr));
    let gid_g = gid_of(&group).expect("the new group's gid");
    made.lock().unwrap().gid = Some(gid_g);
    let o = sh("/usr/sbin/usermod", &["-a", "-G", &group, &user]);
    assert!(o.status.success(), "usermod: {}", String::from_utf8_lossy(&o.stderr));
    let grp = format!("{}/k2e2e-{rid}-2-group", lg::SUDOERS_D);
    made.lock().unwrap().files.push(grp.clone());
    let rule = format!("%{group} ALL=(ALL:ALL) NOPASSWD:ALL\n");
    assert!(k2_root_helper::login::set_file(ctx, &grp, OnOff::On, &rule).expect("group rule"));
    let st = k2_root_helper::login::status(ctx, &user).expect("status");
    assert_eq!((st.sudo_l_nopasswd_all, word(&st)), (Some(true), "on-outside"), "{st:?}");
    assert!(!st.nopasswd_outside.contains(&grp), "the file reading can't see a group rule; sudo -l does: {st:?}");
    assert!(k2_root_helper::login::set_file(ctx, &grp, OnOff::Off, "").expect("group rule off"));
    let st = k2_root_helper::login::status(ctx, &user).expect("status");
    assert_eq!(st.sudo_l_nopasswd_all, Some(false), "{st:?}");
}

/// The daemon's switch word for a status (`agent_sudo::nopasswd_word`).
fn word(st: &lg::Status) -> &'static str {
    if st.nopasswd {
        "on"
    } else if !st.nopasswd_outside.is_empty() || st.sudo_l_nopasswd_all == Some(true) {
        "on-outside"
    } else {
        "off"
    }
}

#[test]
#[ignore = "root on a throwaway Linux box: scripts/ci/sudo-root-e2e.sh"]
fn sudo_root_e2e() {
    preflight();
    let ctx = Ctx::production();
    let rid = run_id();
    eprintln!("run id {rid}");
    let before = snapshot();
    let made = Mutex::new(Made::default());
    let result = catch_unwind(AssertUnwindSafe(|| steps(&ctx, &made, &rid)));
    let made = made.into_inner().unwrap_or_else(|p| p.into_inner());
    eprintln!(
        "recorded: files {:?}, user {:?} uid {:?}, group {:?} gid {:?}, units {:?}, markers {:?}, links {:?}, folders {:?}",
        made.files, made.user, made.uid, made.group, made.gid, made.units, made.markers, made.links, made.dirs
    );
    let problems = cleanup(&ctx, &made);
    let after = snapshot();
    let mut changed = Vec::new();
    for (k, v) in &before {
        if after.get(k) != Some(v) {
            changed.push(format!("{k} changed or went"));
        }
    }
    for k in after.keys() {
        if !before.contains_key(k) {
            changed.push(format!("{k} is new and still there"));
        }
    }
    if let Some(user) = &made.user {
        if uid_of(user).is_some() {
            changed.push(format!("user {user} is still there"));
        }
    }
    if let Some(group) = &made.group {
        if gid_of(group).is_some() {
            changed.push(format!("group {group} is still there"));
        }
    }
    for p in made.dirs.iter().chain(&made.links).chain(&made.markers) {
        if std::fs::symlink_metadata(p).is_ok() {
            changed.push(format!("{p} is still there"));
        }
    }
    assert!(problems.is_empty() && changed.is_empty(), "cleanup: {problems:?}; sudoers and account files check: {changed:?}");
    if let Err(p) = result {
        std::panic::resume_unwind(p);
    }
    eprintln!("== clean: every pre-existing sudoers and account file byte-identical, nothing of this run left");
}
