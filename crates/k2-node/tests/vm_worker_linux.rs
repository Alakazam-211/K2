//! `k2-node vm-worker` as root's `k2vmw-<key>` unit starts it (step 8e2):
//! fd 0 the guest's stream, fd 1 the node's channel, fd 2 stderr, after
//! `setpriv` dropped to the lease's ids; argv `vm-worker <uid> <gid>`.
//! Linux only (the pool's hosts).
//!
//! Unprivileged (CI) these show each refusal and which check made it. The
//! drop itself needs root: as root, [`as_root_the_worker_drops_hardens_and_relays`]
//! runs the real `setpriv` line and a whole job (run on a pool host, 12-03).
//! `K2_NODE_BIN` points at a k2-node build when the test binary runs on
//! another machine than it was built on.
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use k5_guest_proto::{Exit, GuestFrame, Ready, PROTO, STDOUT};
use k2_node::vmworker::{EXIT_OK, EXIT_SETUP};

fn job() -> Vec<u8> {
    let mut b = Vec::new();
    for f in [
        GuestFrame::Ready(Ready {
            proto: PROTO,
            guest_version: "0.1.0".into(),
        }),
        GuestFrame::Out(STDOUT, b"hello\n".to_vec()),
        GuestFrame::Exit(Exit {
            code: Some(0),
            signal: None,
            oom_in_guest: false,
            timed_out: false,
        }),
    ] {
        b.extend(f.encode().unwrap());
    }
    b
}

fn bin() -> String {
    std::env::var("K2_NODE_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_k2-node").to_string())
}

fn ids() -> (u32, u32) {
    // SAFETY: plain getters.
    unsafe { (libc::getuid(), libc::getgid()) }
}

/// What the unit sets up: the two streams at 0 and 1, nothing past 2 (or
/// `extra_fd` planted), and NoNewPrivs (the unit's NoNewPrivileges=yes).
fn wire(cmd: &mut Command, g: i32, n: i32, extra_fd: bool) {
    // SAFETY: only dup2, close_range and prctl between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(g, 0) < 0 || libc::dup2(n, 1) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_close_range, 3 as libc::c_uint, libc::c_uint::MAX, 0 as libc::c_uint) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if extra_fd && libc::dup2(2, 5) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Run the worker unprivileged with `args` after `vm-worker`: its exit
/// code and stderr.
fn refused(args: &[String], env: &[(&str, &str)], extra_fd: bool) -> (Option<i32>, String) {
    let (_g_far, g_near) = UnixStream::pair().unwrap();
    let (_n_far, n_near) = UnixStream::pair().unwrap();
    let mut cmd = Command::new(bin());
    cmd.arg("vm-worker").args(args).env_clear().stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    wire(&mut cmd, g_near.as_raw_fd(), n_near.as_raw_fd(), extra_fd);
    let out = cmd.output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// argv ids the checks before the drop check accept: the test's own, or
/// as root (0 is refused) the root test's.
fn own_ids() -> Vec<String> {
    let (u, g) = match ids() {
        (0, _) => test_ids(),
        own => own,
    };
    vec![u.to_string(), g.to_string()]
}

/// Ids nothing on the host uses (`K2_VMW_TEST_IDS=uid:gid`; default
/// the spike's ids on a pool host).
fn test_ids() -> (u32, u32) {
    std::env::var("K2_VMW_TEST_IDS")
        .ok()
        .and_then(|v| v.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
        .unwrap_or((2_000_000_002, 2_000_000_000))
}

#[test]
fn a_planted_environment_name_is_refused() {
    for (k, v) in [
        ("NOTIFY_SOCKET", "/run/x"),
        ("CREDENTIALS_DIRECTORY", "/run/x"),
        ("LISTEN_FDS", "1"),
        ("K2_ANYTHING", "1"),
    ] {
        let (code, err) = refused(&own_ids(), &[("MEMORY_PRESSURE_WATCH", "/dev/null"), (k, v)], false);
        assert_eq!(code, Some(EXIT_SETUP as i32), "{k}: {err}");
        assert!(err.contains("environment name") && err.contains(k), "{k}: {err}");
    }
}

#[test]
fn a_planted_wrong_uid_or_gid_is_refused() {
    let (u, g) = ids();
    if u == 0 {
        eprintln!("as root, the root test covers this");
        return;
    }
    for (args, what) in [
        (vec![(u + 1).to_string(), g.to_string()], "Uid is"),
        (vec![u.to_string(), (g + 1).to_string()], "Gid is"),
    ] {
        let (code, err) = refused(&args, &[], false);
        assert_eq!(code, Some(EXIT_SETUP as i32), "{err}");
        assert!(err.contains(what), "{what}: {err}");
    }
}

#[test]
fn an_fd_past_stderr_is_refused() {
    let (code, err) = refused(&own_ids(), &[], true);
    assert_eq!(code, Some(EXIT_SETUP as i32), "{err}");
    assert!(err.contains("fds open past stderr: [5]"), "{err}");
}

#[test]
fn anything_but_root_s_argv_is_refused() {
    let (u, g) = ids();
    for args in [
        vec![],
        vec![u.to_string()],
        vec![u.to_string(), g.to_string(), "--x".into()],
        vec!["0".into(), g.to_string()],
    ] {
        let (code, err) = refused(&args, &[], false);
        assert_eq!(code, Some(EXIT_SETUP as i32), "{args:?}: {err}");
        assert!(err.contains("argv"), "{args:?}: {err}");
    }
}

/// Unprivileged, the exact-drop check is what stops it (a test runner has
/// a bounding set, at the least): exit 6 and nothing read from the guest.
#[test]
fn unprivileged_the_drop_check_refuses_before_any_guest_byte() {
    if ids().0 == 0 {
        return;
    }
    let (mut g_far, g_near) = UnixStream::pair().unwrap();
    let (_n_far, n_near) = UnixStream::pair().unwrap();
    g_far.write_all(&job()).unwrap();
    let mut cmd = Command::new(bin());
    cmd.arg("vm-worker").args(own_ids()).env_clear().stderr(Stdio::piped());
    wire(&mut cmd, g_near.as_raw_fd(), n_near.as_raw_fd(), false);
    let out = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(EXIT_SETUP as i32), "{err}");
    assert!(
        ["Groups is", "CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"].iter().any(|w| err.contains(w)),
        "{err}"
    );
    // The whole job is still unread in the guest's stream.
    let mut g_near = g_near;
    g_near.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut back = vec![0u8; job().len()];
    g_near.read_exact(&mut back).unwrap();
    assert_eq!(back, job());
    drop(g_far);
}

fn status_field(pid: u32, key: &str) -> Option<String> {
    let t = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    t.lines().find_map(|l| l.strip_prefix(key).map(|v| v.trim().to_string()))
}

fn wait_for(mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Root's launch for real: `setpriv` to [`test_ids`], then the
/// worker checks the drop, filters itself, and relays a job.
#[test]
fn as_root_the_worker_drops_hardens_and_relays() {
    if ids().0 != 0 {
        eprintln!("skipped: the setpriv drop needs root (run on a pool host)");
        return;
    }
    let (u, g) = test_ids();
    let drop_to = |uid: u32| {
        let (g_far, g_near) = UnixStream::pair().unwrap();
        let (n_far, n_near) = UnixStream::pair().unwrap();
        let mut cmd = Command::new("/usr/bin/setpriv");
        cmd.args([
            format!("--reuid={u}"),
            format!("--regid={g}"),
            format!("--groups={g}"),
            "--inh-caps=-all".into(),
            "--bounding-set=-all".into(),
            "--".into(),
            bin(),
            "vm-worker".into(),
            uid.to_string(),
            g.to_string(),
        ])
        .env_clear()
        .env("MEMORY_PRESSURE_WATCH", "/dev/null")
        .stderr(Stdio::piped());
        wire(&mut cmd, g_near.as_raw_fd(), n_near.as_raw_fd(), false);
        let child = cmd.spawn().unwrap();
        drop((g_near, n_near));
        (child, g_far, n_far)
    };

    // A planted wrong uid in argv, the drop itself right: refused.
    let (child, _g, _n) = drop_to(u + 1);
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(EXIT_SETUP as i32), "{err}");
    assert!(err.contains("Uid is"), "{err}");
    eprintln!("planted wrong uid: exit {:?}: {}", out.status.code(), err.trim());

    let (mut child, mut guest, mut node) = drop_to(u);
    let pid = child.id();
    assert!(wait_for(|| status_field(pid, "Seccomp:").as_deref() == Some("2")), "the worker's filter is on");
    let t = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let lines: Vec<&str> = t
        .lines()
        .filter(|l| ["Uid:", "Gid:", "Groups:", "Cap", "NoNewPrivs:", "Seccomp:"].iter().any(|k| l.starts_with(k)))
        .collect();
    eprintln!("worker /proc/{pid}/status:\n{}", lines.join("\n"));
    assert_eq!(
        status_field(pid, "Uid:").unwrap().split_whitespace().collect::<Vec<_>>(),
        vec![u.to_string(); 4]
    );
    assert_eq!(
        status_field(pid, "Gid:").unwrap().split_whitespace().collect::<Vec<_>>(),
        vec![g.to_string(); 4]
    );
    assert_eq!(status_field(pid, "Groups:").as_deref(), Some(g.to_string().as_str()));
    for k in ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"] {
        assert_eq!(status_field(pid, k).as_deref(), Some("0000000000000000"), "{k}");
    }
    assert_eq!(status_field(pid, "NoNewPrivs:").as_deref(), Some("1"));
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits")).unwrap();
    let core = limits.lines().find(|l| l.starts_with("Max core file size")).unwrap();
    assert_eq!(core.split_whitespace().skip(4).take(2).collect::<Vec<_>>(), ["0", "0"], "{core}");

    node.write_all(b"down").unwrap();
    let mut d = [0u8; 4];
    guest.read_exact(&mut d).unwrap();
    assert_eq!(&d, b"down");
    guest.write_all(&job()).unwrap();
    let mut up = vec![0u8; job().len()];
    node.read_exact(&mut up).unwrap();
    assert_eq!(up, job());
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(EXIT_OK as i32), "{st:?}");
}
