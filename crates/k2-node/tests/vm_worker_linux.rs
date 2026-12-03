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
    cmd.arg("vm-worker").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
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
    // One filter more than this test runs under (a compute job has its
    // own already), with no new privileges, before any byte.
    let own: u32 = status_field(std::process::id(), "Seccomp_filters:").and_then(|v| v.parse().ok()).unwrap_or(0);
    assert!(
        wait_for(|| status_field(pid, "Seccomp_filters:").and_then(|v| v.parse::<u32>().ok()) == Some(own + 1)),
        "the worker's own filter is on"
    );
    assert_eq!(status_field(pid, "Seccomp:").as_deref(), Some("2"));
    assert_eq!(status_field(pid, "NoNewPrivs:").as_deref(), Some("1"));
    // Exactly fds 3 and 4.
    let mut fds: Vec<String> = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    fds.sort();
    assert_eq!(fds, ["3", "4"]);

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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(k2_node::vmworker::EXIT_SETUP as i32), "{st:?}");
}
