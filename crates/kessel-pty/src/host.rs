//! The typed client: a controller's whole view of a host, without the wire
//! protocol.
//!
//! ```no_run
//! use kessel_pty::host::{Event, Host, HostConfig, SessionId, SpawnSpec};
//!
//! # fn main() -> Result<(), kessel_pty::host::Error> {
//! let config = HostConfig::new(kessel_pty::Names::KESSEL, "/usr/local/bin/kessel-ptyd", "/var/lib/my-app/pty");
//! let host = Host::connect_or_launch(&config)?;
//! let id = SessionId::random()?;
//! let mut spec = SpawnSpec::new(["/bin/sh", "-c", "echo hello"]);
//! spec.env = vec![("PATH".into(), "/usr/bin:/bin".into())];
//! let key = host.spawn(&id, &spec)?;
//! let mut stream = host.attach(&key, 0)?;
//! while let Some(event) = stream.next_event()? {
//!     match event {
//!         Event::Gap { wanted, first } => eprintln!("lost {} bytes", first - wanted),
//!         Event::Output { bytes, .. } => print!("{}", String::from_utf8_lossy(&bytes)),
//!         Event::Live { .. } => {}
//!         Event::Exited { status, .. } => {
//!             eprintln!("exited: {status:?}");
//!             host.ack_exit(&key)?;
//!         }
//!         Event::Detached { next } => {
//!             // Still running; the stream ended (overrun, another attach,
//!             // a host upgrade): attach again at `next`.
//!             stream = host.attach(&key, next)?;
//!         }
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! A replacement controller (a new process after the old one died) does
//! the same with [`Host::connect_existing`], [`Host::list`] and
//! [`Host::attach`] at the next offset it hadn't consumed. A
//! [`SessionKey`] is bound to the host's boot and the child's pid, so a key
//! from before a host restart, or for a session whose id was reused, is
//! refused ([`Error::LostContinuity`]) instead of reaching another child.
//!
//! What a controller is told, and what it must not assume:
//!
//! - a [`Event::Gap`] comes first when the bytes it asked for are gone
//!   (the ring wrapped while nobody read): only `first - wanted` bytes are
//!   missing, exactly;
//! - output below the attach-time end is [`Phase::Backlog`] (written while
//!   nobody was attached), then one [`Event::Live`], then [`Phase::Live`];
//! - [`Event::Exited`] only after every byte the child wrote was delivered;
//!   [`Host::ack_exit`] then lets the host forget the session;
//! - [`Event::Detached`] when the stream ends while the child runs: the
//!   transport was lost, not the child;
//! - an operation whose request was sent but not answered is
//!   [`Error::UnknownOutcome`]. Never repeat input or a spawn after one:
//!   [`Host::find`] says whether the spawn happened.
//!
//! Every call blocks; [`Host`] is `Send + Sync` and cheap to clone, so a
//! worker thread can own a [`Stream`] while another drives the host.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::client::{Client, ConnectError, DataStream};
use crate::launch;
use crate::names::Names;
use crate::paths::Paths;
use crate::proto::{self, Reply, Request, SessionInfo, SessionState, Sig, SigTarget};

/// Attaches tried while the ring keeps wrapping past each one's start.
const ATTACH_TRIES: u32 = 20;
/// How far before the live end a retried attach starts.
const ATTACH_TAIL: u64 = 64 << 10;

/// Why an operation failed. Each case says what the caller may do next.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Another owner is connected and [`Takeover::Refuse`] was asked.
    Busy,
    /// This controller was replaced by a newer owner. Its streams are
    /// closed; it must not act on the sessions any more.
    Evicted,
    /// No host is reachable for this state home (none running, or it went
    /// away).
    Unavailable(String),
    /// The host refused this controller (wrong key, another user's socket
    /// or directory, a key file with the wrong owner or mode).
    Unauthorized(String),
    /// The host speaks no protocol this client does, or lacks a capability
    /// the request needs.
    Incompatible(String),
    /// The session this key names is not the one running (the host
    /// restarted, or the session is gone).
    LostContinuity(String),
    /// The host refused the operation (`code` is the host's refusal code).
    Refused {
        /// The refusal code (part of the protocol: stable).
        code: String,
        /// Free text; never parse it.
        detail: String,
    },
    /// A budget is full ([`crate::server::Limits`]).
    LimitReached {
        /// `too_many_sessions`, `list_full`, `list_too_large` or
        /// `too_many_held`.
        code: String,
        /// Free text; never parse it.
        detail: String,
    },
    /// An attach asked for an offset past what the session has written.
    FutureOffset {
        /// The offset asked for.
        wanted: u64,
        /// The session's end when it was asked.
        end: u64,
    },
    /// The request was sent but no answer came: it may or may not have
    /// happened. Don't repeat it blindly; reconcile first ([`Host::find`]).
    UnknownOutcome(String),
    /// The [`HostConfig`] can't work as given.
    Config(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Busy => write!(f, "another owner is connected"),
            Error::Evicted => write!(f, "replaced by a newer owner"),
            Error::Unavailable(s) => write!(f, "host unavailable: {s}"),
            Error::Unauthorized(s) => write!(f, "not authorized: {s}"),
            Error::Incompatible(s) => write!(f, "incompatible host: {s}"),
            Error::LostContinuity(s) => write!(f, "lost continuity: {s}"),
            Error::Refused { code, detail } => write!(f, "refused: {code} {detail}"),
            Error::LimitReached { code, detail } => write!(f, "limit reached: {code} {detail}"),
            Error::FutureOffset { wanted, end } => write!(f, "offset {wanted} is past the session's end {end}"),
            Error::UnknownOutcome(s) => write!(f, "unknown outcome: {s}"),
            Error::Config(s) => write!(f, "configuration: {s}"),
        }
    }
}

impl std::error::Error for Error {}

fn from_connect(e: ConnectError) -> Error {
    match e {
        ConnectError::Io(e) => match e.kind() {
            io::ErrorKind::PermissionDenied => Error::Unauthorized(e.to_string()),
            _ => Error::Unavailable(e.to_string()),
        },
        ConnectError::Refused { code, detail } => match code.as_str() {
            "busy" => Error::Busy,
            "proto" => Error::Incompatible(format!("protocol: {detail}")),
            _ => Error::Unauthorized(format!("{code} {detail}")),
        },
        ConnectError::Protocol(s) => Error::Incompatible(s),
    }
}

fn from_reply_error(code: String, detail: String) -> Error {
    match code.as_str() {
        "too_many_sessions" | "list_full" | "list_too_large" | "too_many_held" => Error::LimitReached { code, detail },
        "unknown_session" => Error::LostContinuity("the host has no such session".into()),
        _ => Error::Refused { code, detail },
    }
}

/// What to do when another owner is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takeover {
    /// Fail with [`Error::Busy`].
    Refuse,
    /// Replace it: the host evicts the old owner and closes its streams.
    Evict,
}

/// Everything a controller tells the client. Nothing is read from the
/// environment.
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// The names the host binary was built with ([`Names::KESSEL`] for
    /// `kessel-ptyd`).
    pub names: Names,
    /// The host executable: an absolute path the caller trusts (it runs
    /// with the caller's identity). Used only to launch one.
    pub helper: PathBuf,
    /// The private state home: absolute, one host per home.
    pub home: PathBuf,
    /// This controller's version, bound into the handshake MAC.
    pub client_version: String,
    /// What to do when another owner is connected. Default
    /// [`Takeover::Refuse`].
    pub takeover: Takeover,
    /// The orphan timeout a launched host gets, in seconds (the host's
    /// floor is 120). `None`: the host's default.
    pub orphan_secs: Option<u64>,
    /// State homes this one was moved from: a host started before the move
    /// listens under the old home's socket.
    pub previous_homes: Vec<PathBuf>,
    /// How long to wait for any one answer. Default 10 s.
    pub timeout: Duration,
}

impl HostConfig {
    /// A configuration with the defaults: refuse to take over, host's own
    /// orphan timeout, 10 s answers.
    pub fn new(names: Names, helper: impl Into<PathBuf>, home: impl Into<PathBuf>) -> HostConfig {
        HostConfig {
            names,
            helper: helper.into(),
            home: home.into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            takeover: Takeover::Refuse,
            orphan_secs: None,
            previous_homes: Vec::new(),
            timeout: Duration::from_secs(10),
        }
    }

    fn check(&self, launching: bool) -> Result<Paths, Error> {
        if !self.home.is_absolute() {
            return Err(Error::Config("home must be an absolute path".into()));
        }
        if launching && !self.helper.is_absolute() {
            return Err(Error::Config("helper must be an absolute path".into()));
        }
        if self.timeout.is_zero() {
            return Err(Error::Config("timeout must be above zero".into()));
        }
        Ok(Paths::from_home(&self.home, &self.names))
    }
}

/// A session's id, chosen by the controller. Unique for the host's
/// lifetime: never reuse one for a new session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionId(String);

impl SessionId {
    /// 128 random bits, hex.
    pub fn random() -> Result<SessionId, Error> {
        let b = crate::auth::random_bytes::<16>().map_err(|e| Error::Unavailable(format!("random: {e}")))?;
        Ok(SessionId(crate::auth::hex(&b)))
    }

    /// An id of the caller's (1 to 256 bytes).
    pub fn new(id: impl Into<String>) -> Result<SessionId, Error> {
        let id = id.into();
        if id.is_empty() || id.len() > 256 {
            return Err(Error::Config("a session id is 1 to 256 bytes".into()));
        }
        Ok(SessionId(id))
    }

    /// The id as the host knows it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One session in one host boot: its id, the child's pid and the host's
/// boot id. Persist it (its [`Display`](std::fmt::Display) form parses back
/// with [`str::parse`]) to find the session again from a new controller.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    boot_id: String,
    pid: i32,
    id: SessionId,
}

impl SessionKey {
    /// The session's id.
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// The child's pid.
    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// The boot of the host the session runs in.
    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }
}

impl std::fmt::Display for SessionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.boot_id, self.pid, self.id)
    }
}

impl std::str::FromStr for SessionKey {
    type Err = Error;

    fn from_str(s: &str) -> Result<SessionKey, Error> {
        let bad = || Error::Config(format!("not a session key: {s:?}"));
        let mut it = s.splitn(3, ':');
        let boot_id = it.next().filter(|b| !b.is_empty()).ok_or_else(bad)?.to_string();
        let pid = it.next().and_then(|p| p.parse().ok()).ok_or_else(bad)?;
        let id = SessionId::new(it.next().ok_or_else(bad)?).map_err(|_| bad())?;
        Ok(SessionKey { boot_id, pid, id })
    }
}

/// What to run. The child gets exactly `env`: nothing is inherited from
/// the host or the controller.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    /// The program and its arguments (`argv[0]` is looked up on `env`'s
    /// `PATH` when it has no `/`).
    pub argv: Vec<String>,
    /// The child's complete environment.
    pub env: Vec<(String, String)>,
    /// Working directory; `None`: the host's.
    pub cwd: Option<PathBuf>,
    /// Terminal width.
    pub cols: u16,
    /// Terminal height.
    pub rows: u16,
    /// This session's ring size; `None`: the host's default (4 MiB).
    pub ring_bytes: Option<u64>,
    /// Opaque, non-secret data the host keeps with the session and returns
    /// in [`Host::list`] (at most 64 KiB serialized).
    pub meta: serde_json::Value,
    /// Keep the PTY open after the child exits until [`Host::release_pty`].
    pub hold_pty: bool,
}

impl SpawnSpec {
    /// `argv` on an 80×24 terminal with an empty environment.
    pub fn new<I, S>(argv: I) -> SpawnSpec
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        SpawnSpec {
            argv: argv.into_iter().map(Into::into).collect(),
            env: Vec::new(),
            cwd: None,
            cols: 80,
            rows: 24,
            ring_bytes: None,
            meta: serde_json::Value::Null,
            hold_pty: false,
        }
    }
}

/// How a child ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitStatus {
    /// Its exit code, if it exited.
    pub code: Option<i32>,
    /// The signal that ended it, if one did.
    pub signal: Option<i32>,
}

/// Whether a session's child runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// The child runs.
    Running,
    /// The child exited; the record stays until [`Host::ack_exit`].
    Exited(ExitStatus),
}

/// One session as the host reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// The session's key.
    pub key: SessionKey,
    /// Running or exited.
    pub state: RunState,
    /// The oldest offset still in the ring.
    pub start: u64,
    /// The offset one past the last byte the child wrote.
    pub end: u64,
    /// Terminal width.
    pub cols: u16,
    /// Terminal height.
    pub rows: u16,
    /// The spawn's (or the last update's) meta.
    pub meta: serde_json::Value,
}

/// What [`Host::stats`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Sessions the host keeps.
    pub sessions: usize,
    /// Input bytes it holds for all sessions, not yet written to their
    /// PTYs (0 from a host that doesn't report it).
    pub input_queued: u64,
}

/// Something the host tells its owner outside any request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// A session's child exited (its stream still delivers what is left).
    Exited {
        /// The session.
        id: SessionId,
        /// How it ended.
        status: ExitStatus,
    },
    /// An attached stream fell behind the ring and was closed.
    Overrun {
        /// The session.
        id: SessionId,
        /// Bytes the stream missed.
        lost_bytes: u64,
    },
    /// No owner was connected for half the orphan timeout.
    OrphanWarning {
        /// Seconds until the host ends the sessions.
        seconds_left: u64,
    },
}

struct Inner {
    client: Client,
    evicted: bool,
    events: std::collections::VecDeque<HostEvent>,
}

/// The owner connection to one host. Clone it freely; clones share the
/// connection.
#[derive(Clone)]
pub struct Host {
    inner: Arc<Mutex<Inner>>,
    boot_id: Arc<str>,
    version: Arc<str>,
    timeout: Duration,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host").field("boot_id", &self.boot_id).field("version", &self.version).finish_non_exhaustive()
    }
}

impl Host {
    /// Connect to the host already running for `config.home`. Never
    /// launches one: [`Error::Unavailable`] when none answers.
    pub fn connect_existing(config: &HostConfig) -> Result<Host, Error> {
        let paths = config.check(false)?;
        Host::connect(config, &paths)
    }

    /// Connect to the running host, or launch `config.helper` for the home
    /// first when none answers. A host that is running is always used:
    /// this never starts a second one, and never restarts one.
    pub fn connect_or_launch(config: &HostConfig) -> Result<Host, Error> {
        let paths = config.check(true)?;
        match Host::connect(config, &paths) {
            Err(Error::Unavailable(_)) => {}
            other => return other,
        }
        let orphan = config.orphan_secs.map(|s| s.to_string());
        let orphan_env = config.names.orphan_env();
        let mut extra: Vec<(&str, &str)> = Vec::new();
        if let Some(o) = &orphan {
            extra.push((orphan_env.as_str(), o.as_str()));
        }
        launch::spawn_detached(&config.names, &config.helper, &config.home, &extra).map_err(|e| Error::Unavailable(format!("launch: {e}")))?;
        // The launcher returns once the host listens.
        Host::connect(config, &paths)
    }

    fn connect(config: &HostConfig, paths: &Paths) -> Result<Host, Error> {
        let mut paths = paths.clone();
        paths.sock = paths.live_client_sock(&config.previous_homes);
        // No key yet: nothing has started for this home.
        if !paths.key.exists() {
            return Err(Error::Unavailable(format!("no host for {}", config.home.display())));
        }
        let client = Client::connect_owner_within(&paths, &config.client_version, config.takeover == Takeover::Evict, config.timeout).map_err(from_connect)?;
        let boot_id: Arc<str> = client.hello.boot_id.as_str().into();
        let version: Arc<str> = client.hello.ptyd_version.as_str().into();
        Ok(Host { inner: Arc::new(Mutex::new(Inner { client, evicted: false, events: Default::default() })), boot_id, version, timeout: config.timeout })
    }

    /// The host's boot id: the same across its in-place upgrades, new
    /// when a new host starts.
    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    /// The host's version (as it reported it on connect).
    pub fn version(&self) -> &str {
        &self.version
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    /// One request. `mutating`: an unanswered request is
    /// [`Error::UnknownOutcome`] (else the host is unavailable).
    fn request(&self, body: Request, what: &str, mutating: bool) -> Result<Reply, Error> {
        let mut g = self.lock();
        if g.evicted {
            return Err(Error::Evicted);
        }
        let r = g.client.request(body);
        if r.is_err() {
            // The host may have said why before it closed (an eviction):
            // read what it sent.
            g.drain_unread(self.timeout);
        }
        // Events read while waiting.
        let queued: Vec<Reply> = g.client.events.drain(..).collect();
        for e in queued {
            g.note_event(e);
        }
        if g.evicted {
            return Err(Error::Evicted);
        }
        match r {
            Ok(Reply::Error { code, detail }) => Err(from_reply_error(code, detail)),
            Ok(reply) => Ok(reply),
            Err(e) if mutating => Err(Error::UnknownOutcome(format!("{what}: {e}"))),
            Err(e) => Err(Error::Unavailable(format!("{what}: {e}"))),
        }
    }

    fn check_boot(&self, key: &SessionKey) -> Result<(), Error> {
        if key.boot_id != *self.boot_id {
            return Err(Error::LostContinuity(format!("the key is from host boot {}, this host is boot {}", key.boot_id, self.boot_id)));
        }
        Ok(())
    }

    /// The key names the session the host has now: same boot, and the same
    /// child under its id (a key for another child is never acted on).
    fn check_key(&self, key: &SessionKey) -> Result<(), Error> {
        self.status(key).map(|_| ())
    }

    /// Start `spec` as session `id`. On [`Error::UnknownOutcome`] the child
    /// may be running: call [`Host::find`] before anything else, never
    /// spawn again blindly.
    pub fn spawn(&self, id: &SessionId, spec: &SpawnSpec) -> Result<SessionKey, Error> {
        if spec.hold_pty && !proto::holds_pty(&self.version) {
            return Err(Error::Incompatible(format!("host {} doesn't hold terminals", self.version)));
        }
        let body = Request::Spawn {
            sid: id.0.clone(),
            argv: spec.argv.clone(),
            env: spec.env.clone(),
            cwd: spec.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            cols: spec.cols,
            rows: spec.rows,
            ring_bytes: spec.ring_bytes,
            meta: spec.meta.clone(),
            hold_pty: spec.hold_pty,
        };
        match self.request(body, "spawn", true)? {
            Reply::Spawned { pid, .. } => Ok(SessionKey { boot_id: self.boot_id.to_string(), pid, id: id.clone() }),
            other => Err(Error::Incompatible(format!("spawn answered {other:?}"))),
        }
    }

    /// Every session the host keeps, sorted by id.
    pub fn list(&self) -> Result<Vec<Status>, Error> {
        match self.request(Request::List, "list", false)? {
            Reply::Sessions { sessions } => Ok(sessions.into_iter().filter_map(|s| self.status_of(s)).collect()),
            other => Err(Error::Incompatible(format!("list answered {other:?}"))),
        }
    }

    fn status_of(&self, s: SessionInfo) -> Option<Status> {
        let id = SessionId::new(s.sid).ok()?;
        Some(Status {
            key: SessionKey { boot_id: self.boot_id.to_string(), pid: s.pid, id },
            state: match s.state {
                SessionState::Running => RunState::Running,
                SessionState::Exited { code, signal, .. } => RunState::Exited(ExitStatus { code, signal }),
            },
            start: s.ring_start,
            end: s.ring_end,
            cols: s.cols,
            rows: s.rows,
            meta: s.meta,
        })
    }

    /// The session with this id, if the host has one: how a controller
    /// reconciles a spawn whose outcome it doesn't know.
    pub fn find(&self, id: &SessionId) -> Result<Option<Status>, Error> {
        Ok(self.list()?.into_iter().find(|s| s.key.id == *id))
    }

    /// The session this key names. [`Error::LostContinuity`] when the host
    /// has no such session, or a different child under its id.
    pub fn status(&self, key: &SessionKey) -> Result<Status, Error> {
        self.check_boot(key)?;
        match self.find(&key.id)? {
            Some(s) if s.key == *key => Ok(s),
            Some(s) => Err(Error::LostContinuity(format!("session {} is now pid {}, not {}", key.id, s.key.pid, key.pid))),
            None => Err(Error::LostContinuity(format!("session {} is gone", key.id))),
        }
    }

    /// Stream the session's output from `from`. Bytes before the ring's
    /// start are reported as a [`Event::Gap`]; an offset past the end is
    /// refused ([`Error::FutureOffset`]). A new attach to the same session
    /// ends the previous stream ([`Event::Detached`]).
    pub fn attach(&self, key: &SessionKey, from: u64) -> Result<Stream, Error> {
        let status = self.status(key)?;
        if from > status.end {
            return Err(Error::FutureOffset { wanted: from, end: status.end });
        }
        // The host answers an attach by queueing `attached`; if the ring
        // wraps past the stream's start before that reply is written (a
        // program writing fast), it closes the connection instead (and
        // tells the owner `overrun`). That is no answer about the session:
        // try again nearer the live end (the bytes before the new start are
        // reported as a gap, from `from`, as always).
        let ticket = {
            let g = self.lock();
            if g.evicted {
                return Err(Error::Evicted);
            }
            g.client.attach_ticket()
        };
        let mut at = from;
        let mut tries = 0;
        let data = loop {
            // Not under the owner's lock: connecting and the handshake may
            // take up to the timeout.
            match ticket.attach(key.id.as_str(), at) {
                Ok(d) => break d,
                Err(ConnectError::Refused { code, .. }) if code == "stale_owner" => {
                    self.lock().evicted = true;
                    return Err(Error::Evicted);
                }
                Err(ConnectError::Refused { code, detail }) if code == "boot_changed" => return Err(Error::LostContinuity(detail)),
                Err(ConnectError::Refused { code, detail }) => return Err(from_reply_error(code, detail)),
                Err(ConnectError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof && tries < ATTACH_TRIES => {
                    tries += 1;
                    let now = self.status(key)?;
                    at = at.max(now.end.saturating_sub(ATTACH_TAIL));
                    std::thread::sleep(Duration::from_millis(10 * tries as u64));
                }
                Err(other) => return Err(from_connect(other)),
            }
        };
        if from > data.end {
            return Err(Error::FutureOffset { wanted: from, end: data.end });
        }
        let (start, end) = (data.start, data.end);
        Ok(Stream { host: self.clone(), key: key.clone(), data, wanted: from, first: start, end, pos: start, gap_told: false, live_told: false, done: false })
    }

    /// Set the terminal size.
    pub fn resize(&self, key: &SessionKey, cols: u16, rows: u16) -> Result<(), Error> {
        self.check_key(key)?;
        self.ok(Request::Resize { sid: key.id.0.clone(), cols, rows }, "resize")
    }

    /// Send a signal to the session's process group, leader or the
    /// terminal's foreground group.
    pub fn signal(&self, key: &SessionKey, sig: Sig, target: SigTarget) -> Result<(), Error> {
        self.check_key(key)?;
        self.ok(Request::Signal { sid: key.id.0.clone(), sig, target }, "signal")
    }

    /// End the session: `SIGHUP` to its group, `SIGKILL` after `grace`.
    /// Returns once the child was reaped.
    pub fn kill(&self, key: &SessionKey, grace: Duration) -> Result<(), Error> {
        self.check_key(key)?;
        self.ok(Request::Kill { sid: key.id.0.clone(), grace_ms: Some(grace.as_millis() as u64) }, "kill")
    }

    /// Forget an exited session, once its stream delivered
    /// [`Event::Exited`].
    pub fn ack_exit(&self, key: &SessionKey) -> Result<(), Error> {
        self.check_key(key)?;
        self.ok(Request::AckExit { sid: key.id.0.clone() }, "ack_exit")
    }

    /// Replace the session's meta.
    pub fn update_meta(&self, key: &SessionKey, meta: serde_json::Value) -> Result<(), Error> {
        self.check_key(key)?;
        self.ok(Request::UpdateMeta { sid: key.id.0.clone(), meta }, "update_meta")
    }

    /// Close a terminal kept by [`SpawnSpec::hold_pty`].
    /// The session's record may already be acknowledged, so only the boot
    /// is checked.
    pub fn release_pty(&self, key: &SessionKey) -> Result<(), Error> {
        self.check_boot(key)?;
        self.ok(Request::ReleasePty { sid: key.id.0.clone() }, "release_pty")
    }

    /// Stop the host. With `end_sessions` false it is refused
    /// (`sessions_running`, `holding_pty`) while a child runs or a terminal
    /// is held; with true every child gets `SIGHUP`, then `SIGKILL`.
    pub fn shutdown(&self, end_sessions: bool) -> Result<(), Error> {
        self.ok(Request::Shutdown { end_sessions }, "shutdown")
    }

    /// What the host holds now (`ping`).
    pub fn stats(&self) -> Result<Stats, Error> {
        match self.request(Request::Ping, "ping", false)? {
            Reply::Pong { sessions, input_queued, .. } => Ok(Stats { sessions, input_queued }),
            other => Err(Error::Incompatible(format!("ping answered {other:?}"))),
        }
    }

    /// Replace the host's binary in place with `exe` (an absolute path to a
    /// file this user owns and nobody else can write): the host checks its
    /// sha256 and `--selftest` first, keeps every session, and answers
    /// before the exec. This connection and every stream then end
    /// (`Detached`): connect again (same boot id) and attach at each
    /// stream's next offset. A refused upgrade (`upgrade_failed`) changes
    /// nothing.
    pub fn upgrade(&self, exe: &std::path::Path) -> Result<(), Error> {
        let bytes = std::fs::read(exe).map_err(|e| Error::Config(format!("{}: {e}", exe.display())))?;
        let sha256 = crate::auth::sha256_hex(&bytes);
        self.ok(Request::Upgrade { exe: exe.to_string_lossy().into_owned(), sha256: Some(sha256) }, "upgrade")
    }

    fn ok(&self, body: Request, what: &str) -> Result<(), Error> {
        match self.request(body, what, true)? {
            Reply::Ok => Ok(()),
            other => Err(Error::Incompatible(format!("{what} answered {other:?}"))),
        }
    }

    /// The next event from the host, waiting up to `within`. `Ok(None)`
    /// when none came. The wait is in short slices, so other threads using
    /// this `Host` aren't held up for all of it.
    pub fn next_event(&self, within: Duration) -> Result<Option<HostEvent>, Error> {
        const SLICE: Duration = Duration::from_millis(50);
        let deadline = Instant::now() + within;
        loop {
            let mut g = self.lock();
            if let Some(e) = g.events.pop_front() {
                return Ok(Some(e));
            }
            if g.evicted {
                return Err(Error::Evicted);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            // macOS refuses a timeout on a socket the peer closed (EINVAL)
            // while its last frames are still readable; reads on it don't
            // block then anyway.
            let _ = g.client.conn.set_timeout(Some(left.min(SLICE)));
            let r = g.client.next_event();
            let _ = g.client.conn.set_timeout(Some(self.timeout));
            match r {
                Ok(e) => g.note_event(e),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                Err(e) => return Err(Error::Unavailable(e.to_string())),
            }
        }
    }
}

impl Inner {
    /// Frames the host sent before it closed the connection.
    fn drain_unread(&mut self, timeout: Duration) {
        // macOS refuses a timeout on a socket the peer closed (EINVAL);
        // reads on it don't block then anyway.
        let _ = self.client.conn.set_timeout(Some(Duration::from_millis(200)));
        while let Ok(f) = self.client.conn.recv() {
            if f.id.is_none() {
                self.client.events.push_back(f.body);
            }
        }
        // The connection may still be fine (a slow answer): later requests
        // wait as long as configured.
        let _ = self.client.conn.set_timeout(Some(timeout));
    }

    fn note_event(&mut self, e: Reply) {
        let id = |sid: String| SessionId::new(sid).ok();
        match e {
            Reply::Evicted => self.evicted = true,
            Reply::Exited { sid, code, signal, .. } => {
                if let Some(id) = id(sid) {
                    self.events.push_back(HostEvent::Exited { id, status: ExitStatus { code, signal } });
                }
            }
            Reply::Overrun { sid, lost_bytes } => {
                if let Some(id) = id(sid) {
                    self.events.push_back(HostEvent::Overrun { id, lost_bytes });
                }
            }
            Reply::OrphanWarning { seconds_left } => self.events.push_back(HostEvent::OrphanWarning { seconds_left }),
            _ => {}
        }
    }
}

/// Which part of a stream a byte belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Written before the attach (while nobody, or another stream, read).
    Backlog,
    /// Written after the attach.
    Live,
}

/// What a [`Stream`] delivers, in this order: at most one `Gap`, backlog
/// `Output`, one `Live`, live `Output`, then `Exited` or `Detached`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Bytes from `wanted` up to `first` are gone (the ring wrapped).
    Gap {
        /// The offset asked for.
        wanted: u64,
        /// The first offset that will be delivered.
        first: u64,
    },
    /// Output at `offset`. Backlog output never runs past the attach-time
    /// end: it ends exactly there.
    Output {
        /// The offset of `bytes[0]`.
        offset: u64,
        /// Backlog or live.
        phase: Phase,
        /// The bytes.
        bytes: Vec<u8>,
    },
    /// The backlog is delivered; `next` is the first live offset.
    Live {
        /// The first offset written after the attach.
        next: u64,
    },
    /// The child exited and every byte it wrote was delivered.
    Exited {
        /// How it ended.
        status: ExitStatus,
        /// One past the last byte (also the next offset).
        end: u64,
    },
    /// The stream ended while the child may still run (another attach, an
    /// overrun, a host upgrade): attach again at `next` (after a host
    /// upgrade, from a new connection). A newer owner is
    /// [`Error::Evicted`] instead.
    Detached {
        /// The first offset not delivered.
        next: u64,
    },
}

/// One session's output, from the attach offset on. Dropping it detaches;
/// the session keeps running.
pub struct Stream {
    host: Host,
    key: SessionKey,
    data: DataStream,
    wanted: u64,
    first: u64,
    end: u64,
    pos: u64,
    gap_told: bool,
    live_told: bool,
    done: bool,
}

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stream").field("key", &self.key).field("pos", &self.pos).field("end", &self.end).finish_non_exhaustive()
    }
}

impl Stream {
    /// The session.
    pub fn key(&self) -> &SessionKey {
        &self.key
    }

    /// The next offset this stream will deliver.
    pub fn next_offset(&self) -> u64 {
        self.pos
    }

    /// A handle that writes input to the session (usable from another
    /// thread). Only the current owner's streams write: once a newer
    /// owner connects, this stream is closed and input fails.
    pub fn input(&self) -> Result<Input, Error> {
        let sock = self.data.stream.try_clone().map_err(|e| Error::Unavailable(e.to_string()))?;
        no_sigpipe(&sock);
        Ok(Input { sock })
    }

    /// The next event; `Ok(None)` after `Exited` or `Detached`.
    pub fn next_event(&mut self) -> Result<Option<Event>, Error> {
        if self.done {
            return Ok(None);
        }
        if !self.gap_told {
            self.gap_told = true;
            if self.first > self.wanted {
                return Ok(Some(Event::Gap { wanted: self.wanted, first: self.first }));
            }
        }
        if !self.live_told && self.pos >= self.end {
            self.live_told = true;
            return Ok(Some(Event::Live { next: self.pos }));
        }
        let mut buf = vec![0u8; 64 << 10];
        // Backlog reads stop exactly at the attach-time end.
        let limit = if self.pos < self.end { ((self.end - self.pos) as usize).min(buf.len()) } else { buf.len() };
        let n = loop {
            match self.data.read(&mut buf[..limit]) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // The descriptor was made non-blocking elsewhere: wait for
                // data instead of ending a healthy stream.
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_poll(&self.data.stream, libc::POLLIN),
                // A broken transport is a detach, not an exit.
                Err(_) => break 0,
            }
        };
        if n == 0 {
            return self.ended().map(Some);
        }
        buf.truncate(n);
        let offset = self.pos;
        self.pos += n as u64;
        let phase = if offset < self.end { Phase::Backlog } else { Phase::Live };
        Ok(Some(Event::Output { offset, phase, bytes: buf }))
    }

    /// EOF: an exit only when the host says the child exited and every
    /// byte was delivered.
    /// A newer owner: [`Error::Evicted`] (this controller must stop). The
    /// owner connection gone too (a host upgrade, or the host itself):
    /// `Detached`, as the child may still run; a reconnect says which.
    fn ended(&mut self) -> Result<Event, Error> {
        self.done = true;
        match self.host.status(&self.key) {
            Ok(status) => match status.state {
                RunState::Exited(st) if self.pos >= status.end => Ok(Event::Exited { status: st, end: self.pos }),
                _ => Ok(Event::Detached { next: self.pos }),
            },
            Err(Error::Unavailable(_)) | Err(Error::UnknownOutcome(_)) => Ok(Event::Detached { next: self.pos }),
            Err(e) => Err(e),
        }
    }
}

/// Writes input to one session's terminal. Input is never repeated: on an
/// error, some of the bytes may have been delivered
/// ([`Error::UnknownOutcome`]).
pub struct Input {
    sock: UnixStream,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Input").finish_non_exhaustive()
    }
}

impl Input {
    /// Write all of `bytes`, blocking while the session's input queue is
    /// full (the host's backpressure).
    pub fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.sock.write_all(bytes).map_err(|e| Error::UnknownOutcome(format!("input: {e}")))
    }

    /// Write as much of `bytes` as the session takes now, without waiting:
    /// `Ok(0)` when its input queue is full (the host's backpressure; try
    /// again later). The stream's reader is unaffected.
    pub fn try_send(&mut self, bytes: &[u8]) -> Result<usize, Error> {
        // macOS blocks a Unix-socket send even with MSG_DONTWAIT; only the
        // descriptor's own flag is honoured everywhere. It is set for this
        // one send: the stream's reader, which shares the flag, waits out a
        // WouldBlock it meets meanwhile instead of ending.
        let fd = self.sock.as_raw_fd();
        // SAFETY: fcntl on our own socket.
        let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if fl < 0 {
            return Err(Error::UnknownOutcome(format!("input: {}", io::Error::last_os_error())));
        }
        // SAFETY: as above.
        unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) };
        let r = send_once(&self.sock, bytes, libc::MSG_DONTWAIT);
        // SAFETY: as above; restores the flags read before.
        unsafe { libc::fcntl(fd, libc::F_SETFL, fl) };
        match r {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(Error::UnknownOutcome(format!("input: {e}"))),
        }
    }
}

/// Plain blocking writes, for callers that handle partial writes
/// themselves.
impl Write for Input {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        send(&self.sock, buf, 0)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A blocking `send(2)`: waits for room, even while another handle has
/// the shared descriptor non-blocking for a moment ([`Input::try_send`]).
fn send(sock: &UnixStream, buf: &[u8], flags: libc::c_int) -> io::Result<usize> {
    loop {
        match send_once(sock, buf, flags) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_poll(sock, libc::POLLOUT),
            other => return other,
        }
    }
}

/// One `send(2)` with `flags`, never raising `SIGPIPE` (Linux
/// `MSG_NOSIGNAL`; macOS sets `SO_NOSIGPIPE` on the socket, see
/// [`no_sigpipe`]).
fn send_once(sock: &UnixStream, buf: &[u8], flags: libc::c_int) -> io::Result<usize> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = flags | libc::MSG_NOSIGNAL;
    loop {
        // SAFETY: a send from a valid buffer on our socket.
        let n = unsafe { libc::send(sock.as_raw_fd(), buf.as_ptr() as *const libc::c_void, buf.len(), flags) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Writes to a socket whose peer is gone fail with `EPIPE` instead of
/// raising `SIGPIPE` (macOS: `SO_NOSIGPIPE`; Linux uses `MSG_NOSIGNAL`).
fn no_sigpipe(sock: &UnixStream) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let on: libc::c_int = 1;
        // SAFETY: setsockopt with a valid int option on our socket.
        unsafe {
            libc::setsockopt(
                sock.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                &on as *const libc::c_int as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let _ = sock;
}

/// Block until `sock` is ready for `events` (or hung up).
fn wait_poll(sock: &UnixStream, events: libc::c_short) {
    let mut p = libc::pollfd { fd: sock.as_raw_fd(), events, revents: 0 };
    // SAFETY: one valid pollfd; an error or EINTR just means try again.
    unsafe { libc::poll(&mut p, 1, -1) };
}
