//! Restart proof: a program on a PTY outlives the controller that started it.
//!
//! Controller A launches a private ptyd, spawns a counter on a PTY and
//! records the counter's random nonce, its PID and the next stream offset A
//! has not consumed. A is then killed (`SIGKILL`, no goodbye). Controller B,
//! a new process, connects to the same ptyd, lists its sessions, finds the
//! same child (same nonce, same PID), attaches at A's offset and checks every
//! byte it receives against the counter's deterministic output: nothing
//! repeated, nothing missing, or a gap reported with its exact size. B then
//! types `stop` once and reads the counter's last line and its exit.
//!
//! Scenarios (all of them by default):
//!
//! - `restart`: the default ring. B resumes exactly where A stopped.
//! - `gap`: the smallest ring. The counter overruns it while no controller
//!   is attached; B reports exactly how many bytes it lost.
//! - `host-lost`: the ptyd itself is killed while no controller is
//!   attached. B reports the session as lost and starts nothing new.
//!
//! The test (`tests/restart.rs`) runs the same code, plus an orphan-timeout
//! scenario that needs a debug build of ptyd.
//!
//! ```text
//! cargo build -p k2-ptyd --bins
//! cargo run -p k2-ptyd --example restart                       # finds target/<profile>/k2-ptyd
//! cargo run -p k2-ptyd --example restart -- /path/to/k2-ptyd gap
//! ```
//!
//! Everything lives under a fresh private directory in the temp dir, which
//! is removed at the end. Nothing else is read or written: no installed
//! product, credentials or settings.

#[cfg(unix)]
fn main() {
    proof::role_main_if_requested();
    std::process::exit(proof::example_main());
}

#[cfg(not(unix))]
fn main() {
    eprintln!("ptyd runs on macOS and Linux only");
}

#[cfg(unix)]
pub mod proof {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    use k2_ptyd::auth;
    use k2_ptyd::client::{Client, ConnectError};
    use k2_ptyd::launch;
    use k2_ptyd::paths::Paths;
    use k2_ptyd::proto::{Reply, Request, SessionState};
    use k2_ptyd::ring::MIN_RING;
    use serde::{Deserialize, Serialize};

    /// The env var that turns this program into one of the demo's roles
    /// (`a`, `b` or `counter`). The demo re-runs its own executable for
    /// each role, so A, B and the counter are separate processes.
    pub const ROLE_ENV: &str = "KPTY_DEMO_ROLE";
    const HOME_ENV: &str = "KPTY_DEMO_HOME";
    const RING_ENV: &str = "KPTY_DEMO_RING";
    const LINES_ENV: &str = "KPTY_DEMO_LINES";
    const INTERVAL_ENV: &str = "KPTY_DEMO_INTERVAL_MS";
    const NONCE_ENV: &str = "KPTY_DEMO_NONCE";
    const RECORD_ENV: &str = "KPTY_DEMO_RECORD";
    const WAIT_WRAP_ENV: &str = "KPTY_DEMO_WAIT_WRAP";

    /// The session id the counter runs under.
    pub const SID: &str = "counter";
    /// The counter's exit code after `stop`.
    pub const STOP_EXIT: i32 = 7;
    /// How many complete counter lines A reads before it records.
    const A_READS: u64 = 3;
    /// How many complete live lines B reads past the backlog before `stop`.
    const B_LIVE_LINES: usize = 3;

    type Res<T> = Result<T, String>;

    fn err(what: &str) -> impl Fn(std::io::Error) -> String + '_ {
        move |e| format!("{what}: {e}")
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Scenario {
        /// The default ring: B resumes exactly where A stopped.
        Restart,
        /// The smallest ring, overrun while nobody is attached.
        Gap,
        /// The host is killed while nobody is attached.
        HostLost,
        /// Nobody returns within the orphan timeout (debug ptyd only).
        OrphanExpired,
    }

    impl Scenario {
        pub const EXAMPLE: [Scenario; 3] = [Scenario::Restart, Scenario::Gap, Scenario::HostLost];

        pub fn name(self) -> &'static str {
            match self {
                Scenario::Restart => "restart",
                Scenario::Gap => "gap",
                Scenario::HostLost => "host-lost",
                Scenario::OrphanExpired => "orphan-expired",
            }
        }

        pub fn parse(s: &str) -> Option<Scenario> {
            [Scenario::Restart, Scenario::Gap, Scenario::HostLost, Scenario::OrphanExpired].into_iter().find(|sc| sc.name() == s)
        }

        fn ring(self) -> Option<u64> {
            (self == Scenario::Gap).then_some(MIN_RING as u64)
        }

        /// Counter lines per tick: the gap scenario writes fast enough to
        /// wrap the smallest ring within a second or two.
        fn lines_per_tick(self) -> u64 {
            if self == Scenario::Gap {
                200
            } else {
                1
            }
        }

        fn interval_ms(self) -> u64 {
            if self == Scenario::Gap {
                10
            } else {
                20
            }
        }
    }

    /// How to run the demo.
    pub struct Options {
        /// The ptyd executable.
        pub ptyd: PathBuf,
        /// Orphan timeout for [`Scenario::OrphanExpired`], in milliseconds.
        /// ptyd honours a value below its 120 s floor only in a debug build.
        pub orphan_ms: u64,
    }

    /// What A recorded before it was killed.
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
    pub struct Record {
        /// The counter's random nonce (also in the session's `meta`).
        pub nonce: String,
        /// The counter's PID, as ptyd reported it on spawn.
        pub pid: i32,
        /// The ptyd's PID (the counter's parent, as the counter reported it).
        pub ptyd_pid: i32,
        /// The stream offset of the counter's first `tick` line.
        pub base: u64,
        /// The next offset A had not consumed (always at a line boundary).
        pub next: u64,
        /// The last tick A consumed.
        pub last_tick: u64,
    }

    /// What B found.
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
    pub enum Outcome {
        Resumed(Resumed),
        /// The session can't be resumed. B starts nothing in its place.
        Lost {
            reason: String,
            /// The counter's PID no longer runs.
            child_gone: bool,
        },
    }

    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
    pub struct Resumed {
        /// The session's PID in ptyd's list.
        pub pid: i32,
        /// The nonce in the session's `meta` and in every line B read.
        pub nonce: String,
        /// The offset B asked for (A's `next`).
        pub wanted: u64,
        /// The first offset ptyd delivered.
        pub first: u64,
        /// Bytes lost between the two: `first - wanted`.
        pub gap: u64,
        /// The ring's end when B attached: bytes from `first` to here were
        /// written while no controller was attached.
        pub backlog_end: u64,
        /// The first complete tick B read.
        pub first_tick: u64,
        /// Bytes B read and matched against the counter's output.
        pub verified_bytes: u64,
        /// Ticks the counter wrote in all (from its final `done` line).
        pub ticks_total: u64,
        /// The counter's exit code (from ptyd's `exited` event).
        pub exit_code: Option<i32>,
    }

    /// One scenario's result.
    #[derive(Debug)]
    pub struct Run {
        pub scenario: Scenario,
        pub record: Record,
        pub outcome: Outcome,
        /// ptyd's own log (fixed text, ids and pids only), read before cleanup.
        pub host_log: String,
    }

    // ------------------------------------------------------------ transcript

    /// The counter's line `i`, as the PTY delivers it (ONLCR: `\r\n`).
    pub fn tick_line(nonce: &str, i: u64) -> String {
        format!("tick {nonce} {i}\r\n")
    }

    fn hello_prefix(nonce: &str) -> String {
        format!("hello {nonce} ")
    }

    /// The offset of tick `i` relative to tick 0.
    fn tick_offset(nonce: &str, i: u64) -> u64 {
        (0..i).map(|k| tick_line(nonce, k).len() as u64).sum()
    }

    /// The counter's tick bytes for `[rel, rel + len)` (relative to tick 0),
    /// and the index of the first tick that starts at or after `rel`.
    fn expected_ticks(nonce: &str, rel: u64, len: usize) -> (Vec<u8>, u64) {
        let mut out = Vec::with_capacity(len);
        let mut at = 0u64;
        let mut first_whole = None;
        let mut i = 0u64;
        while out.len() < len {
            let line = tick_line(nonce, i);
            let end = at + line.len() as u64;
            if end > rel {
                if at >= rel && first_whole.is_none() {
                    first_whole = Some(i);
                }
                let skip = rel.saturating_sub(at) as usize;
                let want = (len - out.len()).min(line.len() - skip);
                out.extend_from_slice(&line.as_bytes()[skip..skip + want]);
            }
            at = end;
            i += 1;
        }
        (out, first_whole.unwrap_or(i))
    }

    // ------------------------------------------------------------ roles

    /// Run a role and exit when this process was started as one; return
    /// otherwise. Call it first thing in `main`.
    pub fn role_main_if_requested() {
        let Ok(role) = std::env::var(ROLE_ENV) else { return };
        let code = match role.as_str() {
            "counter" => counter(),
            "a" => print_tagged("record", controller_a()),
            "b" => print_tagged("report", controller_b()),
            other => {
                eprintln!("unknown {ROLE_ENV}={other}");
                2
            }
        };
        std::process::exit(code);
    }

    fn print_tagged<T: Serialize>(tag: &str, r: Res<T>) -> i32 {
        match r.and_then(|v| serde_json::to_string(&v).map_err(|e| e.to_string())) {
            Ok(json) => {
                println!("{tag} {json}");
                let _ = std::io::stdout().flush();
                if tag == "record" {
                    // A stays up until the driver kills it: its owner
                    // connection never closes cleanly.
                    loop {
                        std::thread::sleep(Duration::from_secs(3600));
                    }
                }
                0
            }
            Err(e) => {
                eprintln!("controller {tag}: {e}");
                1
            }
        }
    }

    fn env(name: &str) -> Res<String> {
        std::env::var(name).map_err(|_| format!("{name} is not set"))
    }

    fn env_u64(name: &str) -> Res<u64> {
        env(name)?.parse().map_err(|_| format!("{name} is not a number"))
    }

    /// The child on the PTY: `hello <nonce> pid=<pid> ppid=<ppid>`, then
    /// `tick <nonce> <i>` lines (`KPTY_DEMO_LINES` per tick, one tick every
    /// `KPTY_DEMO_INTERVAL_MS`) until a `stop` line arrives on its input;
    /// then `done <nonce> <ticks>` and exit [`STOP_EXIT`]. Echo is off, so
    /// the output is exactly these lines.
    fn counter() -> i32 {
        let (Ok(nonce), Ok(lines), Ok(interval)) = (env(NONCE_ENV), env_u64(LINES_ENV), env_u64(INTERVAL_ENV)) else {
            eprintln!("counter: missing settings");
            return 2;
        };
        // SAFETY: termios of our own controlling terminal (fd 0).
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut t) == 0 {
                t.c_lflag &= !libc::ECHO;
                libc::tcsetattr(0, libc::TCSANOW, &t);
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                match line {
                    Ok(l) if l.trim() == "stop" => flag.store(true, Ordering::SeqCst),
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        });
        let mut out = std::io::stdout().lock();
        // SAFETY: plain getters.
        let (pid, ppid) = unsafe { (libc::getpid(), libc::getppid()) };
        let _ = writeln!(out, "{}pid={pid} ppid={ppid}", hello_prefix(&nonce));
        let _ = out.flush();
        let mut i = 0u64;
        loop {
            if stop.load(Ordering::SeqCst) {
                let _ = writeln!(out, "done {nonce} {i}");
                let _ = out.flush();
                return STOP_EXIT;
            }
            let mut batch = String::new();
            for _ in 0..lines {
                batch.push_str(&format!("tick {nonce} {i}\n"));
                i += 1;
            }
            if out.write_all(batch.as_bytes()).and_then(|_| out.flush()).is_err() {
                return 1;
            }
            std::thread::sleep(Duration::from_millis(interval));
        }
    }

    /// Controller A: connect as the owner, spawn the counter, read its
    /// first lines from offset 0 and record where it stopped.
    fn controller_a() -> Res<Record> {
        let home = PathBuf::from(env(HOME_ENV)?);
        let ring = std::env::var(RING_ENV).ok().and_then(|s| s.parse().ok());
        let lines = env_u64(LINES_ENV)?;
        let interval = env_u64(INTERVAL_ENV)?;
        let paths = Paths::from_home(&home);
        let mut owner = Client::connect_owner(&paths, "restart-demo-a", true).map_err(|e| format!("connect: {e}"))?;
        let nonce = auth::hex(&auth::random_bytes::<8>().map_err(err("nonce"))?);
        let me = std::env::current_exe().map_err(err("current_exe"))?;
        let reply = owner
            .request(Request::Spawn {
                sid: SID.into(),
                argv: vec![me.to_string_lossy().into_owned()],
                // The child gets exactly this environment.
                env: vec![
                    ("PATH".into(), "/usr/bin:/bin".into()),
                    (ROLE_ENV.into(), "counter".into()),
                    (NONCE_ENV.into(), nonce.clone()),
                    (LINES_ENV.into(), lines.to_string()),
                    (INTERVAL_ENV.into(), interval.to_string()),
                ],
                cwd: None,
                cols: 80,
                rows: 24,
                ring_bytes: ring,
                meta: serde_json::json!({ "nonce": nonce }),
                hold_pty: false,
            })
            .map_err(err("spawn"))?;
        let Reply::Spawned { pid, .. } = reply else {
            return Err(format!("spawn refused: {reply:?}"));
        };
        let mut stream = owner.attach(SID, 0).map_err(|e| format!("attach: {e}"))?;
        stream.stream.set_read_timeout(Some(Duration::from_secs(20))).map_err(err("timeout"))?;
        if stream.start != 0 {
            return Err(format!("attach from 0 started at {}", stream.start));
        }
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).map_err(err("read"))?;
            if n == 0 {
                return Err("the counter's stream ended early".into());
            }
            got.extend_from_slice(&buf[..n]);
            if got.iter().filter(|&&b| b == b'\n').count() as u64 > A_READS {
                break;
            }
        }
        // Line 0 is hello; then whole ticks.
        let text = String::from_utf8_lossy(&got).into_owned();
        let hello_end = text.find("\r\n").ok_or("no hello line")? + 2;
        let hello = &text[..hello_end - 2];
        let rest = hello.strip_prefix(&hello_prefix(&nonce)).ok_or_else(|| format!("unexpected first line {hello:?}"))?;
        let ptyd_pid: i32 = rest
            .split_whitespace()
            .find_map(|kv| kv.strip_prefix("ppid="))
            .and_then(|v| v.parse().ok())
            .ok_or("no ppid in hello")?;
        let self_pid: i32 = rest
            .split_whitespace()
            .find_map(|kv| kv.strip_prefix("pid="))
            .and_then(|v| v.parse().ok())
            .ok_or("no pid in hello")?;
        if self_pid != pid {
            return Err(format!("the counter says pid {self_pid}, ptyd said {pid}"));
        }
        let base = hello_end as u64;
        let ticks = &got[hello_end..];
        let whole = ticks.iter().rposition(|&b| b == b'\n').map(|p| p + 1).ok_or("no whole tick")?;
        let (want, _) = expected_ticks(&nonce, 0, whole);
        if ticks[..whole] != want[..] {
            return Err("the counter's first ticks differ from what it should print".into());
        }
        let last_tick = String::from_utf8_lossy(&ticks[..whole])
            .lines()
            .last()
            .and_then(|l| l.trim_end().rsplit(' ').next().and_then(|n| n.parse().ok()))
            .ok_or("no last tick")?;
        Ok(Record { nonce, pid, ptyd_pid, base, next: base + whole as u64, last_tick })
    }

    /// Controller B: a new process. Find A's session, attach at A's
    /// offset, verify every byte, stop the counter, read its end.
    fn controller_b() -> Res<Outcome> {
        let home = PathBuf::from(env(HOME_ENV)?);
        let rec: Record = serde_json::from_str(&env(RECORD_ENV)?).map_err(|e| format!("record: {e}"))?;
        let paths = Paths::from_home(&home);
        let mut owner = match Client::connect_owner(&paths, "restart-demo-b", true) {
            Ok(c) => c,
            Err(e) => {
                return Ok(Outcome::Lost {
                    reason: format!("the host is unavailable ({}); the session can't be resumed, and nothing is started in its place", describe(&e)),
                    child_gone: wait_gone(rec.pid, Duration::from_secs(10)),
                })
            }
        };
        let list = |owner: &mut Client| -> Res<Option<k2_ptyd::proto::SessionInfo>> {
            match owner.request(Request::List).map_err(err("list"))? {
                Reply::Sessions { sessions } => Ok(sessions.into_iter().find(|s| s.sid == SID)),
                other => Err(format!("list: {other:?}")),
            }
        };
        let Some(mut info) = list(&mut owner)? else {
            return Ok(Outcome::Lost { reason: "the host no longer has the session".into(), child_gone: wait_gone(rec.pid, Duration::from_secs(10)) });
        };
        if std::env::var_os(WAIT_WRAP_ENV).is_some() {
            // Let the ring overwrite A's next offset before attaching.
            let t = Instant::now();
            while info.ring_start <= rec.next {
                if t.elapsed() > Duration::from_secs(30) {
                    return Err(format!("the ring never wrapped past {} (start {})", rec.next, info.ring_start));
                }
                std::thread::sleep(Duration::from_millis(50));
                info = list(&mut owner)?.ok_or("the session vanished")?;
            }
        }
        if let SessionState::Exited { code, signal, .. } = info.state {
            return Ok(Outcome::Lost { reason: format!("the counter exited while detached (code {code:?}, signal {signal:?})"), child_gone: true });
        }
        let nonce = info.meta.get("nonce").and_then(|v| v.as_str()).ok_or("no nonce in the session's meta")?.to_string();
        let mut stream = owner.attach(SID, rec.next).map_err(|e| format!("attach: {e}"))?;
        stream.stream.set_read_timeout(Some(Duration::from_secs(20))).map_err(err("timeout"))?;
        let (first, backlog_end) = (stream.start, stream.end);
        if first < rec.next {
            return Err(format!("asked for offset {} and the host started at {first}", rec.next));
        }
        let mut got = Vec::new();
        let mut buf = [0u8; 64 << 10];
        let mut stopped = false;
        loop {
            let n = stream.read(&mut buf).map_err(err("the data stream (transport) failed"))?;
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            let live = (backlog_end - first) as usize;
            if !stopped && got.len() > live && got[live..].iter().filter(|&&b| b == b'\n').count() >= B_LIVE_LINES {
                // Input once: never resent.
                stream.write_all(b"stop\n").map_err(err("write stop"))?;
                stopped = true;
            }
        }
        if !stopped {
            return Err("the stream ended before B saw live output".into());
        }
        let exit_code = loop {
            match owner.next_event().map_err(err("events"))? {
                Reply::Exited { sid, code, .. } if sid == SID => break code,
                Reply::Overrun { sid, lost_bytes } if sid == SID => return Err(format!("B fell {lost_bytes} bytes behind the ring")),
                _ => {}
            }
        };
        match owner.request(Request::AckExit { sid: SID.into() }).map_err(err("ack_exit"))? {
            Reply::Ok => {}
            other => return Err(format!("ack_exit: {other:?}")),
        }
        // Verify: the bytes from `first` are the counter's ticks from that
        // exact offset, then its `done` line.
        let done_at = got.windows(5).rposition(|w| w == b"done ").ok_or("no done line")?;
        let done = String::from_utf8_lossy(&got[done_at..]).into_owned();
        let ticks_total: u64 = done
            .strip_prefix(&format!("done {nonce} "))
            .and_then(|r| r.trim_end().parse().ok())
            .ok_or_else(|| format!("bad done line {done:?}"))?;
        let rel = first.checked_sub(rec.base).ok_or("the host started before the first tick")?;
        let (want, first_tick) = expected_ticks(&nonce, rel, done_at);
        if got[..done_at] != want[..] {
            let at = got.iter().zip(&want).position(|(a, b)| a != b).unwrap_or(done_at.min(want.len()));
            return Err(format!("byte {} (offset {}) differs from the counter's output", at, first + at as u64));
        }
        if rel + done_at as u64 != tick_offset(&nonce, ticks_total) {
            return Err(format!("the done line says {ticks_total} ticks, the stream ended elsewhere"));
        }
        Ok(Outcome::Resumed(Resumed {
            pid: info.pid,
            nonce,
            wanted: rec.next,
            first,
            gap: first - rec.next,
            backlog_end,
            first_tick,
            verified_bytes: got.len() as u64,
            ticks_total,
            exit_code,
        }))
    }

    fn describe(e: &ConnectError) -> String {
        match e {
            ConnectError::Io(io) => format!("{:?}: {io}", io.kind()),
            other => other.to_string(),
        }
    }

    /// Whether `pid` still runs (a zombie counts as gone).
    pub fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        }
        if cfg!(target_os = "linux") {
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                let state = stat.rsplit(')').next().and_then(|r| r.split_whitespace().next());
                return state != Some("Z");
            }
        }
        true
    }

    fn wait_gone(pid: i32, within: Duration) -> bool {
        let t = Instant::now();
        while alive(pid) {
            if t.elapsed() > within {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    // ------------------------------------------------------------ driver

    /// A private temp root (0700) with the state home inside, the ptyd it
    /// hosts and the role processes. [`Sandbox::close`] stops and removes
    /// everything; `Drop` does the same if a scenario fails half-way.
    struct Sandbox {
        root: PathBuf,
        home: PathBuf,
        paths: Paths,
        serve: Option<Child>,
        roles: Vec<Child>,
        closed: bool,
    }

    impl Sandbox {
        fn new() -> Res<Sandbox> {
            use std::os::unix::fs::DirBuilderExt;
            let tag = auth::hex(&auth::random_bytes::<4>().map_err(err("random"))?);
            let root = std::env::temp_dir().join(format!("kpty-demo-{}-{tag}", std::process::id()));
            std::fs::DirBuilder::new().mode(0o700).create(&root).map_err(err("temp root"))?;
            let home = root.join("state");
            std::fs::DirBuilder::new().mode(0o700).create(&home).map_err(err("state home"))?;
            let paths = Paths::from_home(&home);
            Ok(Sandbox { root, home, paths, serve: None, roles: Vec::new(), closed: false })
        }

        fn role(&mut self, role: &str, envs: &[(&str, String)]) -> Res<usize> {
            let me = std::env::current_exe().map_err(err("current_exe"))?;
            let mut c = Command::new(me);
            c.env(ROLE_ENV, role).env(HOME_ENV, &self.home).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
            for (k, v) in envs {
                c.env(k, v);
            }
            self.roles.push(c.spawn().map_err(err("start a role"))?);
            Ok(self.roles.len() - 1)
        }

        /// The role's `<tag> <json>` line, within `within`.
        fn tagged<T: for<'de> Deserialize<'de>>(&mut self, idx: usize, tag: &str, within: Duration) -> Res<T> {
            let out = self.roles[idx].stdout.take().ok_or("no stdout")?;
            let (tx, rx) = mpsc::channel();
            let prefix = format!("{tag} ");
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines() {
                    let Ok(line) = line else { break };
                    if let Some(json) = line.strip_prefix(&prefix) {
                        let _ = tx.send(json.to_string());
                        return;
                    }
                }
            });
            let json = rx.recv_timeout(within).map_err(|_| format!("controller ended or timed out without a {tag}"))?;
            serde_json::from_str(&json).map_err(|e| format!("{tag}: {e}"))
        }

        fn kill_role(&mut self, idx: usize) -> Res<()> {
            let c = &mut self.roles[idx];
            c.kill().map_err(err("kill"))?;
            c.wait().map_err(err("wait"))?;
            Ok(())
        }

        fn close(mut self) -> Res<String> {
            self.closed = true;
            let log = self.teardown();
            if self.root.exists() {
                return Err(format!("could not remove {}", self.root.display()));
            }
            Ok(log)
        }

        /// Stop the ptyd (if it still answers), reap our own children,
        /// remove the temp root and the short-socket dir. Returns the log.
        fn teardown(&mut self) -> String {
            for c in &mut self.roles {
                if c.try_wait().ok().flatten().is_none() {
                    let _ = c.kill();
                }
                let _ = c.wait();
            }
            if let Ok(mut c) = Client::connect_owner(&self.paths, "restart-demo-cleanup", true) {
                let _ = c.request(Request::Shutdown { end_sessions: true });
                drop(c);
                // Wait for the ptyd to close its socket so nothing writes
                // into the directories below while they are removed.
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(10) && std::os::unix::net::UnixStream::connect(self.paths.client_sock()).is_ok() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            if let Some(mut s) = self.serve.take() {
                let t = Instant::now();
                while s.try_wait().ok().flatten().is_none() && t.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = s.kill();
                let _ = s.wait();
            }
            let log = std::fs::read_to_string(&self.paths.log).unwrap_or_default();
            if self.paths.uses_fallback() {
                if let Some(d) = self.paths.sock.parent() {
                    let _ = std::fs::remove_dir_all(d);
                }
            }
            for _ in 0..20 {
                if std::fs::remove_dir_all(&self.root).is_ok() || !self.root.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            log
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            if !self.closed {
                self.teardown();
            }
        }
    }

    fn wait_listening(paths: &Paths, within: Duration) -> Res<()> {
        let t = Instant::now();
        while !(paths.key.exists() && std::os::unix::net::UnixStream::connect(paths.client_sock()).is_ok()) {
            if t.elapsed() > within {
                return Err("ptyd never listened".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// Run one scenario end to end in its own sandbox.
    pub fn run(opts: &Options, sc: Scenario) -> Res<Run> {
        let mut sb = Sandbox::new()?;
        if sc == Scenario::OrphanExpired {
            // In the foreground (our child), with a short orphan timeout.
            let mut c = Command::new(&opts.ptyd);
            c.arg("--serve")
                .env_clear()
                .env("K2_HOME", &sb.home)
                .env("HOME", &sb.root)
                .env("PATH", "/usr/bin:/bin")
                .env("TMPDIR", std::env::temp_dir())
                .env("K2_PTYD_TEST_ORPHAN_MS", opts.orphan_ms.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit());
            sb.serve = Some(c.spawn().map_err(err("start ptyd --serve"))?);
            wait_listening(&sb.paths, Duration::from_secs(10))?;
        } else {
            launch::spawn_detached(&opts.ptyd, &sb.home, &[]).map_err(err("launch ptyd"))?;
        }

        // Controller A.
        let mut envs = vec![(LINES_ENV, sc.lines_per_tick().to_string()), (INTERVAL_ENV, sc.interval_ms().to_string())];
        if let Some(r) = sc.ring() {
            envs.push((RING_ENV, r.to_string()));
        }
        let a = sb.role("a", &envs)?;
        let record: Record = sb.tagged(a, "record", Duration::from_secs(30))?;
        sb.kill_role(a)?;

        // While no controller is attached.
        match sc {
            Scenario::Restart => std::thread::sleep(Duration::from_millis(300)),
            Scenario::Gap => {}
            Scenario::HostLost => {
                // SAFETY: getpid only.
                let me = unsafe { libc::getpid() };
                if record.ptyd_pid <= 1 || record.ptyd_pid == me {
                    return Err(format!("implausible ptyd pid {}", record.ptyd_pid));
                }
                // SAFETY: the ptyd this sandbox launched (the counter's parent).
                unsafe { libc::kill(record.ptyd_pid, libc::SIGKILL) };
                if !wait_gone(record.ptyd_pid, Duration::from_secs(10)) {
                    return Err("the ptyd survived SIGKILL".into());
                }
            }
            Scenario::OrphanExpired => {
                let s = sb.serve.as_mut().ok_or("no ptyd child")?;
                let t = Instant::now();
                while s.try_wait().map_err(err("wait ptyd"))?.is_none() {
                    if t.elapsed() > Duration::from_millis(opts.orphan_ms) + Duration::from_secs(20) {
                        return Err("the orphan timeout never ended the ptyd".into());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }

        // Controller B: a new process.
        let mut envs = vec![(RECORD_ENV, serde_json::to_string(&record).map_err(|e| e.to_string())?)];
        if sc == Scenario::Gap {
            envs.push((WAIT_WRAP_ENV, "1".into()));
        }
        let b = sb.role("b", &envs)?;
        let outcome: Outcome = sb.tagged(b, "report", Duration::from_secs(90))?;
        let st = sb.roles[b].wait().map_err(err("wait B"))?;
        if !st.success() {
            return Err(format!("controller B exited {st}"));
        }
        let host_log = sb.close()?;
        Ok(Run { scenario: sc, record, outcome, host_log })
    }

    /// What a scenario must show; `Err` says what it didn't.
    pub fn check(run: &Run) -> Res<()> {
        let r = &run.record;
        match (run.scenario, &run.outcome) {
            (Scenario::Restart | Scenario::Gap, Outcome::Resumed(x)) => {
                let gap_ok = if run.scenario == Scenario::Restart { x.gap == 0 } else { x.gap > 0 };
                let checks = [
                    (x.pid == r.pid, "same pid"),
                    (x.nonce == r.nonce, "same nonce"),
                    (x.first == x.wanted + x.gap && x.wanted == r.next, "gap = first - wanted"),
                    (gap_ok, "gap (none on restart, some after a wrap)"),
                    (run.scenario == Scenario::Gap || x.first_tick == r.last_tick + 1, "the tick after A's last"),
                    (x.first_tick > r.last_tick, "no tick repeated"),
                    (x.backlog_end > x.first, "ticks kept coming while detached"),
                    (x.ticks_total > x.first_tick, "live ticks after attach"),
                    (x.exit_code == Some(STOP_EXIT), "exit code after stop"),
                ];
                match checks.iter().find(|(ok, _)| !ok) {
                    Some((_, what)) => Err(format!("{}: {what} failed: {r:?} {x:?}", run.scenario.name())),
                    None => Ok(()),
                }
            }
            (Scenario::HostLost | Scenario::OrphanExpired, Outcome::Lost { child_gone: true, .. }) => {
                if run.scenario == Scenario::OrphanExpired && !run.host_log.contains("orphan timeout: ending sessions") {
                    return Err("orphan-expired: ptyd's log doesn't say the orphan timeout ended the sessions".into());
                }
                Ok(())
            }
            (sc, o) => Err(format!("{}: unexpected outcome {o:?}", sc.name())),
        }
    }

    pub fn print(run: &Run) {
        let r = &run.record;
        println!("== {}", run.scenario.name());
        println!("   A: counter pid {} nonce {} (ptyd pid {}); consumed ticks 0..={}, next offset {}", r.pid, r.nonce, r.ptyd_pid, r.last_tick, r.next);
        println!("   A: killed");
        match &run.outcome {
            Outcome::Resumed(x) => {
                println!("   B: found pid {} nonce {} in the host's list", x.pid, x.nonce);
                if x.gap == 0 {
                    println!("   B: attached at {}: no gap; first tick {}", x.first, x.first_tick);
                } else {
                    println!("   B: asked for {}, host starts at {}: {} bytes lost; first whole tick {}", x.wanted, x.first, x.gap, x.first_tick);
                }
                println!("   B: {} bytes written while detached; {} bytes verified", x.backlog_end - x.first, x.verified_bytes);
                println!("   B: typed stop once; counter wrote {} ticks and exited {:?}", x.ticks_total, x.exit_code);
            }
            Outcome::Lost { reason, child_gone } => {
                println!("   B: lost: {reason}");
                println!("   B: counter pid {} {}", r.pid, if *child_gone { "is gone" } else { "STILL RUNS" });
            }
        }
    }

    /// `restart [PTYD] [SCENARIO...]`.
    pub fn example_main() -> i32 {
        let mut args: Vec<String> = std::env::args().skip(1).collect();
        let ptyd = if args.first().is_some_and(|a| Scenario::parse(a).is_none()) {
            PathBuf::from(args.remove(0))
        } else {
            // `target/<profile>/examples/restart` → `target/<profile>/k2-ptyd`.
            match std::env::current_exe().ok().and_then(|p| p.parent().and_then(Path::parent).map(|d| d.join("k2-ptyd"))) {
                Some(p) => p,
                None => {
                    eprintln!("no ptyd path");
                    return 2;
                }
            }
        };
        let mut scenarios = Vec::new();
        for a in &args {
            match Scenario::parse(a) {
                Some(sc) => scenarios.push(sc),
                None => {
                    eprintln!("usage: restart [PTYD] [restart|gap|host-lost|orphan-expired]...");
                    return 2;
                }
            }
        }
        if scenarios.is_empty() {
            scenarios = Scenario::EXAMPLE.to_vec();
        }
        let opts = Options { ptyd, orphan_ms: 1500 };
        let mut failed = 0;
        for sc in scenarios {
            match run(&opts, sc).and_then(|r| check(&r).map(|_| r)) {
                Ok(r) => print(&r),
                Err(e) => {
                    eprintln!("== {}: FAILED: {e}", sc.name());
                    failed += 1;
                }
            }
        }
        i32::from(failed > 0)
    }
}
