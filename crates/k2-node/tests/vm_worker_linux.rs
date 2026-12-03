//! `k2-node vm-worker` as root will start it: fds 3 and 4 only, then its
//! own sandbox. Linux only (the pool's hosts).
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use k2_guest_proto::{Exit, GuestFrame, Ready, PROTO, STDOUT};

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

fn spawn() -> (std::process::Child, UnixStream, UnixStream) {
    let (g_far, g_near) = UnixStream::pair().unwrap();
    let (n_far, n_near) = UnixStream::pair().unwrap();
    let (g, n) = (g_near.as_raw_fd(), n_near.as_raw_fd());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_k2-node"));
    cmd.arg("vm-worker")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: only dup2 between fork and exec (dup2 clears close-on-exec).
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(g, 3) < 0 || libc::dup2(n, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().unwrap();
    drop((g_near, n_near));
    (child, g_far, n_far)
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

#[test]
fn the_worker_sandboxes_itself_then_relays_a_job() {
    let (mut child, mut guest, mut node) = spawn();
    let pid = child.id();
    // Hardened before any byte: one seccomp filter more than this test
    // runs under, no new privileges, not dumpable, no core. Where /proc
    // hides processes this uid can't ptrace (a compute job's
    // `ProtectProc=invisible`), a non-dumpable worker simply vanishes from
    // view while it runs: that is the proof there, and the filter's own
    // tests (`vmworker::tests::filter`) cover the rest.
    let own: u32 = status_field(std::process::id(), "Seccomp_filters:").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut hidden = false;
    assert!(
        wait_for(|| {
            if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
                hidden = true;
                return true;
            }
            status_field(pid, "Seccomp_filters:").and_then(|v| v.parse::<u32>().ok()) == Some(own + 1)
        }),
        "the worker's own filter is on, or it is hidden as not ptraceable"
    );
    if hidden {
        assert!(child.try_wait().unwrap().is_none(), "hidden because not dumpable, not because it ended");
    } else {
        assert_eq!(status_field(pid, "Seccomp:").as_deref(), Some("2"));
        assert_eq!(status_field(pid, "NoNewPrivs:").as_deref(), Some("1"));
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid has no arguments.
        if unsafe { libc::getuid() } != 0 {
            assert_eq!(std::fs::metadata(format!("/proc/{pid}/environ")).unwrap().uid(), 0, "not dumpable");
        }
        let limits = std::fs::read_to_string(format!("/proc/{pid}/limits")).unwrap();
        let core = limits.lines().find(|l| l.starts_with("Max core file size")).unwrap();
        assert_eq!(core.split_whitespace().skip(4).take(2).collect::<Vec<_>>(), ["0", "0"], "{core}");
    }
    eprintln!(
        "vm-worker hardening seen {}",
        if hidden { "as hidden (ProtectProc)" } else { "in /proc/<pid>/status" }
    );

    node.write_all(b"down").unwrap();
    let mut d = [0u8; 4];
    guest.read_exact(&mut d).unwrap();
    assert_eq!(&d, b"down");
    guest.write_all(&job()).unwrap();
    let mut up = vec![0u8; job().len()];
    node.read_exact(&mut up).unwrap();
    assert_eq!(up, job());
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(k2_node::vmworker::EXIT_OK as i32), "{st:?}");
}

#[test]
fn a_bad_guest_ends_the_worker_with_its_code() {
    let (mut child, mut guest, _node) = spawn();
    guest.write_all(&u32::MAX.to_be_bytes()).unwrap();
    guest.write_all(&[0x42]).unwrap();
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(k2_node::vmworker::EXIT_GUEST_PROTOCOL as i32), "{st:?}");
}

#[test]
fn without_its_two_sockets_it_sets_nothing_up() {
    let st = Command::new(env!("CARGO_BIN_EXE_k2-node"))
        .arg("vm-worker")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(k2_node::vmworker::EXIT_SETUP as i32), "{st:?}");
}

#[test]
fn with_an_environment_or_extra_args_it_sets_nothing_up() {
    // Root's two sockets, but not root's exact invocation: refused before
    // anything else.
    let (_g_far, g_near) = UnixStream::pair().unwrap();
    let (_n_far, n_near) = UnixStream::pair().unwrap();
    for extra_arg in [true, false] {
        let (g, n) = (g_near.as_raw_fd(), n_near.as_raw_fd());
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_k2-node"));
        cmd.arg("vm-worker")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if extra_arg {
            cmd.arg("--x");
        } else {
            cmd.env("K2_ANYTHING", "1");
        }
        // SAFETY: only dup2 between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(g, 3) < 0 || libc::dup2(n, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let st = cmd.status().unwrap();
        assert_eq!(st.code(), Some(k2_node::vmworker::EXIT_SETUP as i32), "extra_arg {extra_arg}: {st:?}");
    }
}
