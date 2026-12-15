//! `kessel-ptyd` on its own: its command line with an empty environment,
//! the typed client, the owner lifecycle and the budgets. Each test runs
//! the real binary against its own temporary state home.

#![cfg(unix)]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use kessel_pty::client::Client;
use kessel_pty::host::{Error, Event, Host, HostConfig, Phase, RunState, SessionId, SessionKey, SpawnSpec, Takeover};
use kessel_pty::paths::Paths;
use kessel_pty::proto::{Reply, Request};
use kessel_pty::Names;

const BIN: &str = env!("CARGO_BIN_EXE_kessel-ptyd");
const N: Names = Names::KESSEL;

static SEQ: AtomicUsize = AtomicUsize::new(0);

/// A temporary state home; its host (if any) is shut down on drop.
struct Home {
    root: PathBuf,
}

impl Home {
    fn new() -> Home {
        let root = PathBuf::from(format!("/tmp/kpt-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Home { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("state")
    }

    fn paths(&self) -> Paths {
        Paths::from_home(&self.home(), &N)
    }

    fn config(&self) -> HostConfig {
        HostConfig::new(N, BIN, self.home())
    }

    /// `kessel-ptyd --launch --home <home> <flags>` with an empty
    /// environment.
    fn launch(&self, flags: &[&str]) {
        let out = Command::new(BIN).env_clear().arg("--launch").arg("--home").arg(self.home()).args(flags).output().unwrap();
        assert!(out.status.success(), "launch: {:?} {}", out.status, String::from_utf8_lossy(&out.stderr));
    }

    fn host_pid(&self) -> Option<i32> {
        std::fs::read_to_string(self.paths().lock).ok()?.trim().parse().ok()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Some(pid) = self.host_pid() {
            if let Ok(mut c) = Client::connect_owner(&self.paths(), "cleanup", true) {
                let _ = c.request(Request::Shutdown { end_sessions: true });
            }
            let t = Instant::now();
            // SAFETY: probing / killing the host this test started.
            while unsafe { libc::kill(pid, 0) } == 0 && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn env() -> Vec<(String, String)> {
    vec![("PATH".into(), "/usr/bin:/bin".into())]
}

fn sh(script: &str) -> SpawnSpec {
    let mut s = SpawnSpec::new(["/bin/sh", "-c", script]);
    s.env = env();
    s
}

/// Read events until `needle` shows up in the output; returns all output.
fn read_until(stream: &mut kessel_pty::host::Stream, needle: &str) -> String {
    let mut out = Vec::new();
    while let Some(ev) = stream.next_event().unwrap() {
        if let Event::Output { bytes, .. } = ev {
            out.extend_from_slice(&bytes);
            if String::from_utf8_lossy(&out).contains(needle) {
                return String::from_utf8_lossy(&out).into_owned();
            }
        }
    }
    panic!("stream ended before {needle:?}: {:?}", String::from_utf8_lossy(&out));
}

// ------------------------------------------------------------ command line

#[test]
fn version_help_and_selftest_need_no_environment() {
    let run = |args: &[&str]| Command::new(BIN).env_clear().args(args).output().unwrap();
    let v = run(&["--version"]);
    assert!(v.status.success());
    assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), format!("kessel-ptyd {} proto {}", kessel_pty::proto::PTYD_VERSION, kessel_pty::proto::PROTO_MAX));
    let h = run(&["--help"]);
    assert!(h.status.success());
    let help = String::from_utf8_lossy(&h.stdout);
    for flag in ["--home", "--orphan-secs", "--max-sessions", "--max-conns", "--max-input-bytes", "--ring-total-bytes", "--max-held", "--hello-timeout-ms"] {
        assert!(help.contains(flag), "help lacks {flag}: {help}");
    }
    let s = run(&["--selftest", "--state-format", "1"]);
    assert!(s.status.success());
    assert_eq!(String::from_utf8_lossy(&s.stdout).trim(), format!("ok {} 1", kessel_pty::proto::PTYD_VERSION));
    // Serving needs a home: none given is a plain failure, a bad flag a
    // usage error, and neither starts anything.
    let no_home = run(&["--serve"]);
    assert_eq!(no_home.status.code(), Some(1), "{}", String::from_utf8_lossy(&no_home.stderr));
    assert!(String::from_utf8_lossy(&no_home.stderr).contains("--home"));
    assert_eq!(run(&["--serve", "--max-sessions", "0"]).status.code(), Some(2));
    assert_eq!(run(&["--launch", "--frobnicate"]).status.code(), Some(2));
    assert_eq!(run(&["--serve", "--home", "relative/path"]).status.code(), Some(1));
}

/// Launched by flags alone (empty environment), the host keeps its home
/// and orphan timeout in its own environment, so a self-upgrade keeps them.
#[test]
fn flags_alone_start_a_host_that_keeps_them_in_its_own_environment() {
    let h = Home::new();
    h.launch(&["--orphan-secs", "300"]);
    let mut c = Client::connect_owner(&h.paths(), "t", false).unwrap();
    let Reply::Pong { env_keys, .. } = c.request(Request::Ping).unwrap() else { panic!() };
    assert!(env_keys.contains(&"KESSEL_PTY_HOME".to_string()), "{env_keys:?}");
    assert!(env_keys.contains(&"KESSEL_PTY_ORPHAN_SECS".to_string()), "{env_keys:?}");
    // Launching again finds it running and starts nothing.
    let pid = h.host_pid().unwrap();
    let again = Command::new(BIN).env_clear().arg("--launch").arg("--home").arg(h.home()).output().unwrap();
    assert_eq!(again.status.code(), Some(3));
    assert_eq!(h.host_pid(), Some(pid));
}

// ------------------------------------------------------------ typed client

#[test]
fn the_typed_client_runs_a_session_from_spawn_to_ack() {
    let h = Home::new();
    let host = Host::connect_or_launch(&h.config()).unwrap();
    let id = SessionId::random().unwrap();
    let key = host.spawn(&id, &sh("read x; echo \"got:$x\"; exit 3")).unwrap();
    assert_eq!(key.boot_id(), host.boot_id());
    let back: SessionKey = key.to_string().parse().unwrap();
    assert_eq!(back, key);

    let mut stream = host.attach(&key, 0).unwrap();
    stream.input().unwrap().send(b"hi\n").unwrap();
    let mut out = Vec::new();
    let mut events = Vec::new();
    while let Some(ev) = stream.next_event().unwrap() {
        match &ev {
            Event::Output { offset, bytes, .. } => {
                assert_eq!(*offset, out.len() as u64, "offsets are contiguous");
                out.extend_from_slice(bytes);
            }
            other => events.push(other.clone()),
        }
    }
    assert!(String::from_utf8_lossy(&out).contains("got:hi"), "{:?}", String::from_utf8_lossy(&out));
    assert_eq!(events.first(), Some(&Event::Live { next: 0 }), "nothing was written before the attach: {events:?}");
    match events.last() {
        Some(Event::Exited { status, end }) => {
            assert_eq!(status.code, Some(3));
            assert_eq!(*end, out.len() as u64);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(host.status(&key).unwrap().state, RunState::Exited(_)));
    host.ack_exit(&key).unwrap();
    assert!(host.find(&id).unwrap().is_none());
    assert!(matches!(host.status(&key), Err(Error::LostContinuity(_))));
}

/// Backlog is delivered up to the attach-time end exactly, then one
/// `Live`; a wrapped ring is one exact `Gap`; a stale key and a future
/// offset are refused.
#[test]
fn gaps_backlog_and_refusals_are_exact() {
    let h = Home::new();
    let host = Host::connect_or_launch(&h.config()).unwrap();
    let id = SessionId::new("wrap").unwrap();
    let mut spec = sh("i=0; while [ $i -lt 20000 ]; do echo \"line $i ................................................\"; i=$((i+1)); done; read x");
    spec.ring_bytes = Some(256 << 10);
    let key = host.spawn(&id, &spec).unwrap();
    // Wait until it has written more than the ring holds.
    let t = Instant::now();
    let st = loop {
        let st = host.status(&key).unwrap();
        if st.start > 0 && st.end > (1 << 20) {
            break st;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "{st:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(matches!(host.attach(&key, st.end + 1000), Err(Error::FutureOffset { .. })));
    let other_boot: SessionKey = format!("{}:{}:{}", "0".repeat(32), key.pid(), id).parse().unwrap();
    assert!(matches!(host.attach(&other_boot, 0), Err(Error::LostContinuity(_))));
    let other_pid: SessionKey = format!("{}:{}:{}", host.boot_id(), key.pid() + 1, id).parse().unwrap();
    assert!(matches!(host.attach(&other_pid, 0), Err(Error::LostContinuity(_))));

    let mut stream = host.attach(&key, 0).unwrap();
    let Some(Event::Gap { wanted: 0, first }) = stream.next_event().unwrap() else { panic!("no gap first") };
    assert!(first > 0);
    let mut pos = first;
    let end;
    loop {
        match stream.next_event().unwrap().expect("event") {
            Event::Output { offset, phase: Phase::Backlog, bytes } => {
                assert_eq!(offset, pos);
                pos += bytes.len() as u64;
            }
            Event::Live { next } => {
                end = next;
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(pos, end, "backlog ends exactly at the live point");
    assert!(end >= st.end);
    // Live output after it is marked live.
    stream.input().unwrap().send(b"\n").unwrap();
    loop {
        match stream.next_event().unwrap().expect("event") {
            Event::Output { phase, offset, .. } => {
                assert_eq!(phase, Phase::Live);
                assert!(offset >= end);
            }
            Event::Exited { status, .. } => {
                assert_eq!(status.code, Some(0));
                break;
            }
            other => panic!("{other:?}"),
        }
    }
}

// ------------------------------------------------------------ owner lifecycle

#[test]
fn a_second_owner_is_busy_unless_it_takes_over() {
    let h = Home::new();
    let a = Host::connect_or_launch(&h.config()).unwrap();
    let b = Host::connect_or_launch(&h.config()).unwrap_err();
    assert!(matches!(b, Error::Busy), "{b}");
    let mut evict = h.config();
    evict.takeover = Takeover::Evict;
    let b = Host::connect_or_launch(&evict).unwrap();
    assert_eq!(a.boot_id(), b.boot_id(), "the same host, not a second one");
    assert!(matches!(a.list(), Err(Error::Evicted)));
    assert!(b.list().is_ok());
}

/// A replaced controller's stream is closed: what it writes after the
/// new owner connected never reaches the child, and it reads nothing more.
#[test]
fn a_replaced_controllers_stream_neither_writes_nor_reads() {
    let h = Home::new();
    let a = Host::connect_or_launch(&h.config()).unwrap();
    let key = a.spawn(&SessionId::new("echo").unwrap(), &sh("while read l; do echo \"got:$l\"; done")).unwrap();
    let mut a_stream = a.attach(&key, 0).unwrap();
    let mut a_input = a_stream.input().unwrap();
    a_input.send(b"a1\n").unwrap();
    read_until(&mut a_stream, "got:a1");

    let mut evict = h.config();
    evict.takeover = Takeover::Evict;
    let b = Host::connect_or_launch(&evict).unwrap();
    // The old stream's socket may still take the bytes; the host must not
    // pass them on.
    let _ = a_input.send(b"stale\n");
    // A's stream ends: no exit (the child runs), and nothing of what A
    // sent after the new owner arrived shows up on it.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        let end = loop {
            match a_stream.next_event() {
                Ok(Some(Event::Output { bytes, .. })) => seen.extend_from_slice(&bytes),
                other => break format!("{other:?}"),
            }
        };
        let _ = tx.send((end, String::from_utf8_lossy(&seen).into_owned()));
    });
    let (end, seen) = rx.recv_timeout(Duration::from_secs(10)).expect("the replaced controller's stream stayed open");
    assert!(end.contains("Evicted") || end.contains("Detached") || end == "Ok(None)", "{end}");
    assert!(!seen.contains("stale"), "{seen:?}");

    let mut b_stream = b.attach(&key, 0).unwrap();
    b_stream.input().unwrap().send(b"b1\n").unwrap();
    let out = read_until(&mut b_stream, "got:b1");
    assert!(!out.contains("stale"), "a replaced controller's input reached the child: {out:?}");
    assert!(out.contains("got:a1"));
}

// ------------------------------------------------------------ budgets

#[test]
fn the_session_budget_refuses_a_spawn_and_frees_on_ack() {
    let h = Home::new();
    h.launch(&["--max-sessions", "2"]);
    let host = Host::connect_existing(&h.config()).unwrap();
    let k1 = host.spawn(&SessionId::new("s1").unwrap(), &sh("sleep 60")).unwrap();
    host.spawn(&SessionId::new("s2").unwrap(), &sh("sleep 60")).unwrap();
    match host.spawn(&SessionId::new("s3").unwrap(), &sh("sleep 60")) {
        Err(Error::LimitReached { code, .. }) => assert_eq!(code, "too_many_sessions"),
        other => panic!("{other:?}"),
    }
    host.kill(&k1, Duration::from_millis(100)).unwrap();
    // An exited record still counts until it is acknowledged.
    assert!(matches!(host.spawn(&SessionId::new("s3").unwrap(), &sh("sleep 60")), Err(Error::LimitReached { .. })));
    host.ack_exit(&k1).unwrap();
    host.spawn(&SessionId::new("s3").unwrap(), &sh("sleep 60")).unwrap();
}

/// However big each session's meta, the whole list fits in one frame: the
/// spawn that would overflow it is refused and the list still answers.
#[test]
fn the_list_always_fits_in_one_frame() {
    let h = Home::new();
    let host = Host::connect_or_launch(&h.config()).unwrap();
    let big = serde_json::json!({ "note": "x".repeat(60_000) });
    let mut spawned = 0;
    let refused = loop {
        let mut spec = sh("sleep 60");
        spec.meta = big.clone();
        match host.spawn(&SessionId::new(format!("m{spawned}")).unwrap(), &spec) {
            Ok(_) => spawned += 1,
            Err(e) => break e,
        }
        assert!(spawned <= 20, "20 records of 60 KB were admitted: the list can no longer fit one frame");
    };
    match refused {
        Error::LimitReached { code, .. } => assert_eq!(code, "list_full"),
        other => panic!("{other:?}"),
    }
    assert!(spawned >= 10, "only {spawned} admitted");
    assert_eq!(host.list().unwrap().len(), spawned);
    // update_meta is held to the same budget.
    let first = host.find(&SessionId::new("m0").unwrap()).unwrap().unwrap().key;
    host.update_meta(&first, serde_json::json!({"small": true})).unwrap();
    let mut spec = sh("sleep 60");
    spec.meta = big.clone();
    host.spawn(&SessionId::new("after-shrink").unwrap(), &spec).unwrap();
    match host.update_meta(&first, big) {
        Err(Error::LimitReached { code, .. }) => assert_eq!(code, "list_full"),
        other => panic!("{other:?}"),
    }
}

/// Input the child doesn't read is held back at the socket, not queued in
/// the host without bound (the default budget: 1 MiB per session).
#[test]
fn input_is_backpressured_at_the_budget() {
    let h = Home::new();
    let host = Host::connect_or_launch(&h.config()).unwrap();
    // Raw mode: a full terminal input buffer makes the PTY refuse writes.
    let key = host.spawn(&SessionId::new("deaf").unwrap(), &sh("stty raw -echo; echo ready; sleep 60")).unwrap();
    let mut stream = host.attach(&key, 0).unwrap();
    read_until(&mut stream, "ready");
    let mut input = stream.input().unwrap();
    input.set_nonblocking(true).unwrap();
    let chunk = vec![b'x'; 64 << 10];
    let mut accepted = 0usize;
    let mut stalled_since: Option<Instant> = None;
    let t = Instant::now();
    while accepted < (16 << 20) && t.elapsed() < Duration::from_secs(20) {
        match input.write(&chunk) {
            Ok(n) => {
                accepted += n;
                stalled_since = None;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let since = *stalled_since.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_secs(2) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("write: {e}"),
        }
    }
    assert!(accepted < (4 << 20), "the host took {accepted} bytes of input the child never read");
    assert!(accepted >= (1 << 20), "the budget itself was refused: {accepted}");
}

/// Connections that never finish the handshake are closed after the
/// handshake timeout, so they can't keep an owner out for good.
#[test]
fn stalled_connections_are_capped_and_expire() {
    let h = Home::new();
    h.launch(&["--max-conns", "4", "--hello-timeout-ms", "500"]);
    let sock = h.paths().client_sock();
    let stalled: Vec<_> = (0..4).map(|_| std::os::unix::net::UnixStream::connect(&sock).unwrap()).collect();
    // Let the host accept them.
    std::thread::sleep(Duration::from_millis(100));
    match Host::connect_existing(&h.config()) {
        Err(Error::Unavailable(_)) => {}
        other => panic!("a connection past max_conns was served: {other:?}"),
    }
    // The host checks its timers at least once a second.
    let t = Instant::now();
    let host = loop {
        match Host::connect_existing(&h.config()) {
            Ok(host) => break host,
            Err(e) => {
                assert!(t.elapsed() < Duration::from_secs(5), "the stalled connections never expired: {e}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    assert!(host.list().unwrap().is_empty());
    // The stalled ones were closed by the host.
    for mut s in stalled {
        // A closed socket: macOS refuses the timeout (EINVAL) and the read
        // ends at once; the challenge may be all there is to read.
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf);
    }
}

/// A self-upgrade keeps the running host's budgets, not the new image's
/// defaults.
#[test]
fn an_upgrade_keeps_the_limits() {
    let h = Home::new();
    h.launch(&["--max-sessions", "1"]);
    let mut c = Client::connect_owner(&h.paths(), "t", false).unwrap();
    let pid = h.host_pid().unwrap();
    // The host upgrades only to a file that is ours and not writable by
    // others: a private copy (a shared build dir may not be).
    let exe = {
        use std::os::unix::fs::PermissionsExt;
        let dir = h.root.join("upgrade-bin");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("kessel-ptyd");
        std::fs::copy(BIN, &p).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        p.to_string_lossy().into_owned()
    };
    let sha = kessel_pty::auth::sha256_hex(&std::fs::read(&exe).unwrap());
    match c.request(Request::Upgrade { exe, sha256: Some(sha) }).unwrap() {
        Reply::Ok => {}
        other => panic!("{other:?}"),
    }
    drop(c);
    let t = Instant::now();
    let host = loop {
        match Host::connect_existing(&h.config()) {
            Ok(host) => break host,
            Err(e) => {
                assert!(t.elapsed() < Duration::from_secs(10), "{e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    assert_eq!(h.host_pid(), Some(pid), "same process");
    let log = std::fs::read_to_string(h.paths().log).unwrap();
    assert!(log.contains("resumed"), "{log}");
    host.spawn(&SessionId::new("one").unwrap(), &sh("sleep 60")).unwrap();
    match host.spawn(&SessionId::new("two").unwrap(), &sh("sleep 60")) {
        Err(Error::LimitReached { code, .. }) => assert_eq!(code, "too_many_sessions"),
        other => panic!("the new image forgot max_sessions: {other:?}"),
    }
}
