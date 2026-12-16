//! `kessel-ptyd` on its own: its command line with an empty environment,
//! the typed client, the owner lifecycle and the budgets. Each test runs
//! the real binary against its own temporary state home.

#![cfg(unix)]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use kessel_pty::client::{Client, Conn, ConnectError};
use kessel_pty::host::{Error, Event, Host, HostConfig, Phase, RunState, SessionId, SessionKey, SpawnSpec, Takeover};
use kessel_pty::paths::Paths;
use kessel_pty::proto::{Frame, Reply, Request, Role};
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
            while alive(pid) && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if alive(pid) {
                // SAFETY: killing the host this test started.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: probing a pid.
    unsafe { libc::kill(pid, 0) == 0 }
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
    let done = h.root.join("done");
    let mut spec = sh(&format!(
        "i=0; while [ $i -lt 20000 ]; do echo \"line $i ................................................\"; i=$((i+1)); done; touch '{}'; read x",
        done.display()
    ));
    spec.ring_bytes = Some(256 << 10);
    let key = host.spawn(&id, &spec).unwrap();
    // Wait until it has written everything (more than the ring holds) and
    // the host has read it all: the end stops moving.
    let t = Instant::now();
    while !done.exists() {
        assert!(t.elapsed() < Duration::from_secs(30), "the writer never finished");
        std::thread::sleep(Duration::from_millis(50));
    }
    let st = loop {
        let a = host.status(&key).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let b = host.status(&key).unwrap();
        if a.end == b.end {
            break b;
        }
        assert!(t.elapsed() < Duration::from_secs(30), "{b:?}");
    };
    assert!(st.start > 0 && st.end > (1 << 20), "{st:?}");
    assert!(matches!(host.attach(&key, st.end + 1000), Err(Error::FutureOffset { .. })));
    let other_boot: SessionKey = format!("{}:{}:{}", "0".repeat(32), key.pid(), id).parse().unwrap();
    assert!(matches!(host.attach(&other_boot, 0), Err(Error::LostContinuity(_))));
    let other_pid: SessionKey = format!("{}:{}:{}", host.boot_id(), key.pid() + 1, id).parse().unwrap();
    assert!(matches!(host.attach(&other_pid, 0), Err(Error::LostContinuity(_))));
    // A key for another child under the same id never acts on this one.
    assert!(matches!(host.resize(&other_pid, 100, 30), Err(Error::LostContinuity(_))));
    assert!(matches!(host.signal(&other_pid, kessel_pty::proto::Sig::Term, kessel_pty::proto::SigTarget::Leader), Err(Error::LostContinuity(_))));
    assert!(matches!(host.kill(&other_pid, Duration::from_millis(10)), Err(Error::LostContinuity(_))));
    assert!(matches!(host.status(&key).unwrap().state, RunState::Running), "the real child was left alone");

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
                other => break other,
            }
        };
        let _ = tx.send((end, String::from_utf8_lossy(&seen).into_owned()));
    });
    let (end, seen) = rx.recv_timeout(Duration::from_secs(10)).expect("the replaced controller's stream stayed open");
    // The old controller learns it was replaced; it is not told to attach
    // again.
    assert!(matches!(end, Err(Error::Evicted)), "{end:?}");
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
/// the host without bound (the default budget: 1 MiB per session). Writing
/// without waiting leaves the stream's reader as it was: later output still
/// arrives.
#[test]
fn input_is_backpressured_at_the_budget() {
    let h = Home::new();
    let host = Host::connect_or_launch(&h.config()).unwrap();
    // Raw mode: a full terminal input buffer makes the PTY refuse writes.
    let go = h.root.join("go");
    let key = host
        .spawn(
            &SessionId::new("deaf").unwrap(),
            &sh(&format!("stty raw -echo; echo ready; while [ ! -e '{}' ]; do sleep 0.05; done; echo later; sleep 60", go.display())),
        )
        .unwrap();
    let mut stream = host.attach(&key, 0).unwrap();
    read_until(&mut stream, "ready");
    let mut input = stream.input().unwrap();
    let chunk = vec![b'x'; 64 << 10];
    let mut accepted = 0usize;
    let mut stalled_since: Option<Instant> = None;
    let t = Instant::now();
    while accepted < (16 << 20) && t.elapsed() < Duration::from_secs(20) {
        match input.try_send(&chunk).unwrap() {
            0 => {
                let since = *stalled_since.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_secs(2) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            n => {
                accepted += n;
                stalled_since = None;
            }
        }
    }
    assert!(accepted < (4 << 20), "the host took {accepted} bytes of input the child never read");
    assert!(accepted >= (1 << 20), "the budget itself was refused: {accepted}");
    // The host holds at most its budget.
    let held = host.stats().unwrap().input_queued;
    assert!(held <= 1 << 20, "the host holds {held} input bytes");
    // The reader is unaffected: output written later still arrives.
    std::fs::write(&go, b"").unwrap();
    read_until(&mut stream, "later");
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
        // ends at once. The host must have closed it: EOF, not a timeout.
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        match s.read_to_end(&mut buf) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(e) => panic!("a stalled connection was not closed by the host: {e}"),
        }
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
    let exe = private_host(&h).to_string_lossy().into_owned();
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

/// The host upgrades only to a file that is ours and not writable by
/// others: a private copy (a shared build dir may not be).
fn private_host(h: &Home) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = h.root.join("upgrade-bin");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("kessel-ptyd");
    std::fs::copy(BIN, &p).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
    p
}

fn spawn_req(sid: &str, script: &str, hold_pty: bool) -> Request {
    Request::Spawn {
        sid: sid.into(),
        argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
        env: env(),
        cwd: None,
        cols: 80,
        rows: 24,
        ring_bytes: None,
        meta: serde_json::Value::Null,
        hold_pty,
    }
}

/// An owner replaced by a takeover is never served again, even for a
/// request that reached the host in the same instant as the takeover: no
/// answer after `evicted`, ever.
#[test]
fn an_evicted_owner_is_never_served_again() {
    let h = Home::new();
    h.launch(&[]);
    let paths = h.paths();
    let key = kessel_pty::auth::read_key(&paths.key).unwrap();
    for round in 0..30 {
        let mut a = Client::connect_owner(&paths, "a", true).unwrap();
        // B gets everything ready up to its hello; then B's hello and A's
        // request go out back to back.
        let mut b = Conn::connect(&paths.client_sock()).unwrap();
        let Reply::Challenge { nonce, .. } = b.recv().unwrap().body else { panic!("no challenge") };
        let nonce = kessel_pty::auth::unhex(&nonce).unwrap();
        let hello = Request::Hello {
            proto: 1,
            client: "b".into(),
            client_version: "b".into(),
            mac: kessel_pty::auth::mac(&key, &nonce, "b"),
            takeover: true,
            role: Role::Owner,
        };
        b.send(&Frame::new(None, hello)).unwrap();
        a.conn.send(&Frame::new(Some(99), spawn_req(&format!("late-{round}"), "sleep 30", false))).unwrap();
        assert!(matches!(b.recv().unwrap().body, Reply::Welcome { .. }));
        // macOS refuses a timeout on a socket the host already closed.
        let _ = a.conn.set_timeout(Some(Duration::from_secs(5)));
        let mut seen = Vec::new();
        while let Ok(f) = a.conn.recv() {
            seen.push(f.body);
        }
        let at = seen.iter().position(|r| *r == Reply::Evicted).unwrap_or_else(|| panic!("round {round}: A was never told: {seen:?}"));
        assert!(seen[at + 1..].is_empty(), "round {round}: the evicted owner was served: {seen:?}");
    }
}

/// An owner replaced by a newer one can't attach a stream over the new
/// owner's: the host refuses it (`stale_owner`) and the new stream works on.
#[test]
fn a_replaced_owner_cannot_attach_over_the_new_owners_stream() {
    let h = Home::new();
    h.launch(&[]);
    let mut a = Client::connect_owner(&h.paths(), "a", false).unwrap();
    assert!(a.hello.epoch.is_some(), "the host reports the owner's epoch");
    match a.request(spawn_req("echo", "while read l; do echo \"got:$l\"; done", false)).unwrap() {
        Reply::Spawned { .. } => {}
        other => panic!("{other:?}"),
    }
    let mut evict = h.config();
    evict.takeover = Takeover::Evict;
    let b = Host::connect_existing(&evict).unwrap();
    let key = b.find(&SessionId::new("echo").unwrap()).unwrap().unwrap().key;
    let mut b_stream = b.attach(&key, 0).unwrap();
    match a.attach("echo", 0) {
        Err(ConnectError::Refused { code, .. }) => assert_eq!(code, "stale_owner"),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("a replaced owner attached a stream"),
    }
    b_stream.input().unwrap().send(b"b\n").unwrap();
    read_until(&mut b_stream, "got:b");
}

/// Every way input reaches the host keeps to the budget: bytes behind an
/// `attach` frame in the same write, and streams that write and hang up,
/// again and again, to a child that never reads.
#[test]
fn every_input_path_keeps_to_the_budget() {
    let h = Home::new();
    h.launch(&["--max-input-bytes", "4096"]);
    let host = Host::connect_existing(&h.config()).unwrap();
    let key = host.spawn(&SessionId::new("deaf").unwrap(), &sh("stty raw -echo; echo ready; sleep 60")).unwrap();
    let mut stream = host.attach(&key, 0).unwrap();
    read_until(&mut stream, "ready");
    drop(stream);
    let paths = h.paths();
    let secret = kessel_pty::auth::read_key(&paths.key).unwrap();
    for round in 0..20 {
        let mut d = Conn::connect(&paths.client_sock()).unwrap();
        d.handshake("t", &secret, "t", Role::Data, false).unwrap();
        let mut bytes = kessel_pty::proto::encode(&Frame::new(Some(1), Request::Attach { sid: "deaf".into(), from: 0, owner_epoch: None })).unwrap();
        bytes.extend(vec![b'x'; 64 << 10]);
        d.stream.set_nonblocking(true).unwrap();
        let mut off = 0;
        let t = Instant::now();
        while off < bytes.len() && t.elapsed() < Duration::from_millis(500) {
            match d.stream.write(&bytes[off..]) {
                Ok(n) => off += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("write: {e}"),
            }
        }
        drop(d);
        std::thread::sleep(Duration::from_millis(50));
        let q = host.stats().unwrap().input_queued;
        assert!(q <= 4096 + (64 << 10), "round {round}: the host holds {q} input bytes with a 4096-byte budget");
    }
}

/// No budget may allow more pending input than an upgrade can carry.
#[test]
fn an_input_budget_an_upgrade_cannot_carry_is_refused() {
    let h = Home::new();
    let launch = |v: &str| Command::new(BIN).env_clear().arg("--launch").arg("--home").arg(h.home()).args(["--max-input-bytes", v]).output().unwrap();
    let over = launch(&(16 * 1024 * 1024 + 1).to_string());
    assert_eq!(over.status.code(), Some(2), "{}", String::from_utf8_lossy(&over.stderr));
    assert!(h.host_pid().is_none(), "nothing was started");
    let at = launch(&(16 * 1024 * 1024).to_string());
    assert!(at.status.success(), "{}", String::from_utf8_lossy(&at.stderr));
}

/// A terminal held past its child's exit counts against the session budget
/// until it is released, even after the exit was acknowledged; `pty:`
/// names are the host's own.
#[test]
fn a_held_terminal_counts_until_released_and_its_name_is_reserved() {
    let h = Home::new();
    h.launch(&["--max-sessions", "1"]);
    let host = Host::connect_existing(&h.config()).unwrap();
    let mut spec = sh("exit 0");
    spec.hold_pty = true;
    let key = host.spawn(&SessionId::new("held").unwrap(), &spec).unwrap();
    let t = Instant::now();
    while !matches!(host.status(&key).unwrap().state, RunState::Exited(_)) {
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    host.ack_exit(&key).unwrap();
    match host.spawn(&SessionId::new("next").unwrap(), &sh("sleep 60")) {
        Err(Error::LimitReached { code, .. }) => assert_eq!(code, "too_many_sessions"),
        other => panic!("a held terminal wasn't counted: {other:?}"),
    }
    // Nor can a new session take the held terminal's id.
    match host.spawn(&SessionId::new("held").unwrap(), &sh("sleep 60")) {
        Err(Error::Refused { code, .. }) => assert_eq!(code, "dup_sid"),
        other => panic!("a held terminal's id was reused: {other:?}"),
    }
    host.release_pty(&key).unwrap();
    host.spawn(&SessionId::new("next").unwrap(), &sh("sleep 60")).unwrap();

    let h2 = Home::new();
    h2.launch(&[]);
    let mut c = Client::connect_owner(&h2.paths(), "t", false).unwrap();
    let (r, _w) = std::os::unix::net::UnixStream::pair().unwrap();
    for (what, reply) in [
        ("hold_fd", c.request_with_fd(Request::HoldFd { name: "pty:x".into() }, &r).unwrap()),
        ("release_fd", c.request(Request::ReleaseFd { name: "pty:x".into() }).unwrap()),
        ("take_fd", c.request(Request::TakeFd { name: "pty:x".into() }).unwrap()),
    ] {
        match reply {
            Reply::Error { code, .. } => assert_eq!(code, "reserved_name", "{what}"),
            other => panic!("{what}: {other:?}"),
        }
    }
}

/// A request that timed out doesn't leave the connection's later requests
/// with a shorter timeout than configured.
#[test]
fn a_timed_out_request_leaves_the_configured_timeout() {
    let h = Home::new();
    let mut cfg = h.config();
    cfg.timeout = Duration::from_secs(1);
    let host = Host::connect_or_launch(&cfg).unwrap();
    // A child that ignores SIGHUP, once it does (a kill then waits out
    // its grace).
    let deaf = |name: &str| {
        let key = host.spawn(&SessionId::new(name).unwrap(), &sh("trap '' HUP; echo armed; sleep 60")).unwrap();
        let mut s = host.attach(&key, 0).unwrap();
        read_until(&mut s, "armed");
        key
    };
    let first = deaf("first");
    // The kill answers after its 3 s grace: past the 1 s timeout.
    assert!(matches!(host.kill(&first, Duration::from_secs(3)), Err(Error::UnknownOutcome(_))));
    // A 600 ms kill fits in the configured 1 s.
    let second = deaf("second");
    host.kill(&second, Duration::from_millis(600)).unwrap();
}

/// Being replaced is reported as such by the event wait too (macOS
/// refuses a timeout on a socket its peer closed).
#[test]
fn a_replaced_owner_hears_it_from_next_event() {
    let h = Home::new();
    let a = Host::connect_or_launch(&h.config()).unwrap();
    let mut evict = h.config();
    evict.takeover = Takeover::Evict;
    let _b = Host::connect_existing(&evict).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    match a.next_event(Duration::from_secs(2)) {
        Err(Error::Evicted) => {}
        other => panic!("{other:?}"),
    }
}

/// An in-place host upgrade ends a stream as `Detached`; a new connection
/// (same boot) attaches at its next offset and the child goes on.
#[test]
fn a_host_upgrade_ends_streams_as_detached_and_they_resume() {
    let h = Home::new();
    let host = Host::connect_or_launch(&h.config()).unwrap();
    let key = host.spawn(&SessionId::new("ticks").unwrap(), &sh("i=0; while :; do echo \"tick $i\"; i=$((i+1)); sleep 0.05; done")).unwrap();
    let mut stream = host.attach(&key, 0).unwrap();
    read_until(&mut stream, "tick 3");
    host.upgrade(&private_host(&h)).unwrap();
    let next = loop {
        match stream.next_event().unwrap() {
            Some(Event::Output { .. }) => continue,
            Some(Event::Detached { next }) => break next,
            other => panic!("{other:?}"),
        }
    };
    let t = Instant::now();
    let again = loop {
        match Host::connect_existing(&h.config()) {
            Ok(host) => break host,
            Err(e) => {
                assert!(t.elapsed() < Duration::from_secs(10), "{e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    assert_eq!(again.boot_id(), host.boot_id());
    let mut resumed = again.attach(&key, next).unwrap();
    let mut out = Vec::new();
    while !String::from_utf8_lossy(&out).contains("tick") {
        match resumed.next_event().unwrap() {
            Some(Event::Output { offset, bytes, .. }) => {
                if out.is_empty() {
                    assert_eq!(offset, next, "resumed exactly where the stream ended");
                }
                out.extend_from_slice(&bytes);
            }
            Some(Event::Live { .. }) => {}
            other => panic!("{other:?}"),
        }
    }
}

/// Waiting input and input written without waiting, from two handles of
/// the same stream at once: the waiting writer never fails for the other's
/// sake, and every byte either took arrives.
#[test]
fn blocking_and_non_blocking_input_share_a_stream() {
    let h = Home::new();
    let host = Host::connect_or_launch(&h.config()).unwrap();
    let go = h.root.join("go");
    let out = h.root.join("out");
    let script = format!("stty raw -echo; echo ready; while [ ! -e '{}' ]; do sleep 0.05; done; exec cat > '{}'", go.display(), out.display());
    let key = host.spawn(&SessionId::new("two").unwrap(), &sh(&script)).unwrap();
    let mut stream = host.attach(&key, 0).unwrap();
    read_until(&mut stream, "ready");
    let mut waiting = stream.input().unwrap();
    let mut eager = stream.input().unwrap();
    // The waiting writer sends more than the host and the sockets hold
    // while the child doesn't read: it blocks until the child reads.
    let big = vec![b'a'; 3 << 20];
    let blocked = std::thread::spawn(move || waiting.send(&big));
    // Meanwhile the other handle keeps trying without waiting, before and
    // while the child reads again, until the waiting writer is done.
    let mut eager_bytes = 0usize;
    let t = Instant::now();
    while !blocked.is_finished() {
        eager_bytes += eager.try_send(b"bbbbbbbb").unwrap();
        if t.elapsed() > Duration::from_secs(1) && !go.exists() {
            std::fs::write(&go, b"").unwrap();
        }
        assert!(t.elapsed() < Duration::from_secs(30), "the waiting writer never finished");
        std::thread::sleep(Duration::from_millis(1));
    }
    blocked.join().unwrap().expect("the waiting writer failed while the other handle wrote without waiting");
    let want = (3 << 20) + eager_bytes;
    let t = Instant::now();
    loop {
        let got = std::fs::metadata(&out).map(|m| m.len() as usize).unwrap_or(0);
        if got >= want {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(30), "the child got {got} of {want} bytes");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(200));
    let got = std::fs::read(&out).unwrap();
    assert_eq!(got.len(), want);
    assert_eq!(got.iter().filter(|b| **b == b'a').count(), 3 << 20);
}

/// An attach ticket made before an in-place upgrade stays an older owner's
/// after it: the owner epoch carries across the exec (the boot id does
/// too), so it can't take the stream of the first owner after the upgrade.
#[test]
fn a_ticket_from_before_an_upgrade_is_stale_after_it() {
    let h = Home::new();
    h.launch(&[]);
    let mut a = Client::connect_owner(&h.paths(), "a", false).unwrap();
    match a.request(spawn_req("echo", "while read l; do echo \"got:$l\"; done", false)).unwrap() {
        Reply::Spawned { .. } => {}
        other => panic!("{other:?}"),
    }
    let ticket = a.attach_ticket();
    let exe = private_host(&h).to_string_lossy().into_owned();
    let sha = kessel_pty::auth::sha256_hex(&std::fs::read(&exe).unwrap());
    match a.request(Request::Upgrade { exe, sha256: Some(sha) }).unwrap() {
        Reply::Ok => {}
        other => panic!("{other:?}"),
    }
    drop(a);
    let t = Instant::now();
    let b = loop {
        match Host::connect_existing(&h.config()) {
            Ok(b) => break b,
            Err(e) => {
                assert!(t.elapsed() < Duration::from_secs(10), "{e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let key = b.find(&SessionId::new("echo").unwrap()).unwrap().unwrap().key;
    let mut b_stream = b.attach(&key, 0).unwrap();
    match ticket.attach("echo", 0) {
        Err(ConnectError::Refused { code, .. }) => assert_eq!(code, "stale_owner"),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("a ticket from before the upgrade attached over the new owner's stream"),
    }
    b_stream.input().unwrap().send(b"b\n").unwrap();
    read_until(&mut b_stream, "got:b");
}
