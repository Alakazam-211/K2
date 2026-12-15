//! Wire protocol: `u32` big-endian length + one UTF-8 JSON
//! object with a `t` tag, at most [`MAX_FRAME`] bytes. Requests carry `id`,
//! responses echo it; events carry none.

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Highest protocol this build speaks.
pub const PROTO_MAX: u32 = 1;
/// Lowest protocol this build still speaks.
pub const PROTO_MIN: u32 = 1;
/// A frame over 1 MiB closes the connection (`frame_too_large`).
pub const MAX_FRAME: usize = 1 << 20;
/// Max size of `meta` on `spawn` / `update_meta`.
pub const MAX_META: usize = 64 * 1024;

/// The host's own version: what it reports in its challenge and
/// `--version`, and what owners compare against (for example
/// [`HOLD_PTY_SINCE`]). It is not this crate's version: it changes only
/// when the host's behaviour does, independent of the crate's releases and
/// of any owner's. 0.2.0 added exec self-upgrade (`upgrade`, `--selftest`,
/// `--resume-state-fd`); 0.3.0 added `spawn{hold_pty}` and `release_pty`.
pub const PTYD_VERSION: &str = "0.3.0";

/// The first ptyd that serves `spawn{hold_pty}` and `release_pty`.
pub const HOLD_PTY_SINCE: &str = "0.3.0";

/// Whether a ptyd reporting `version` holds a pty master when asked
/// (`false` for anything that doesn't parse).
pub fn holds_pty(version: &str) -> bool {
    match (parse_version(version), parse_version(HOLD_PTY_SINCE)) {
        (Some(v), Some(since)) => v >= since,
        _ => false,
    }
}

/// The name a held pty master sits under among ptyd's held fds (so a
/// self-upgrade carries it like any other held fd).
pub fn held_pty_name(sid: &str) -> String {
    format!("pty:{sid}")
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Parse a ptyd version `MAJOR.MINOR.PATCH` (a `-suffix` or `+build` is
/// ignored). `None` for anything else. Used for the owner's upgrade decision
/// and the self-upgrade downgrade guard.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().split(['-', '+']).next()?;
    let mut it = core.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    let c = it.next()?.parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

/// Connection role in `hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The single control client (the owner process). Gets events.
    Owner,
    /// A per-session byte stream (after `attach`).
    Data,
}

/// `signal` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sig {
    Hup,
    Int,
    Term,
    Kill,
}

impl Sig {
    #[cfg(unix)]
    pub fn number(self) -> libc::c_int {
        match self {
            Sig::Hup => libc::SIGHUP,
            Sig::Int => libc::SIGINT,
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
        }
    }
}

/// `signal` target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SigTarget {
    /// `killpg(pid)` only when `getpgid(pid) == pid`, else `kill(pid)`.
    Group,
    /// `kill(pid)`.
    Leader,
    /// `killpg(tcgetpgrp(master))`.
    Foreground,
}

/// Client → ptyd messages. `hello` is the only one without an `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Request {
    Hello {
        proto: u32,
        client: String,
        client_version: String,
        /// hex(HMAC-SHA256(key, nonce ‖ client_version)).
        mac: String,
        takeover: bool,
        role: Role,
    },
    Spawn {
        sid: String,
        argv: Vec<String>,
        /// The complete child environment (nothing is inherited from ptyd).
        env: Vec<(String, String)>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ring_bytes: Option<u64>,
        #[serde(default)]
        meta: serde_json::Value,
        /// Keep the pty master open after the child exits (output read to
        /// the end, input ignored) until [`Request::ReleasePty`]: the pty's
        /// number isn't given to another terminal while processes the
        /// child left behind may still run. From ptyd [`HOLD_PTY_SINCE`];
        /// an older ptyd ignores the field, so the owner checks the version
        /// first. Absent (an older owner): `false`, as before.
        #[serde(default, skip_serializing_if = "is_false")]
        hold_pty: bool,
    },
    /// Close a session's held pty master ([`Request::Spawn::hold_pty`]).
    /// `ok` whether or not one was held.
    ReleasePty {
        sid: String,
    },
    List,
    UpdateMeta {
        sid: String,
        meta: serde_json::Value,
    },
    Resize {
        sid: String,
        cols: u16,
        rows: u16,
    },
    Signal {
        sid: String,
        sig: Sig,
        target: SigTarget,
    },
    FgPgrp {
        sid: String,
    },
    Kill {
        sid: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grace_ms: Option<u64>,
    },
    AckExit {
        sid: String,
    },
    HoldUnixListener {
        name: String,
        path: String,
        mode: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner_uid: Option<u32>,
    },
    /// The fd travels as SCM_RIGHTS on the same message.
    HoldFd {
        name: String,
    },
    TakeFd {
        name: String,
    },
    ReleaseFd {
        name: String,
    },
    Upgrade {
        exe: String,
        /// The sha256 (hex) the exe must have; ptyd
        /// verifies the file it opens, then selftests and execs that file.
        /// Required: an upgrade without it is refused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    Shutdown {
        end_sessions: bool,
    },
    Ping,
    /// Data connections only: after `attached` the connection is raw bytes.
    Attach {
        sid: String,
        from: u64,
    },
}

/// A session's lifecycle state in `list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Running,
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
        at: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub sid: String,
    pub pid: i32,
    pub state: SessionState,
    pub cols: u16,
    pub rows: u16,
    pub ring_start: u64,
    pub ring_end: u64,
    /// Unix seconds.
    pub started_at: u64,
    pub meta: serde_json::Value,
}

/// ptyd → client messages: handshake, responses (with `id`) and events
/// (without).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Reply {
    Challenge {
        nonce: String,
        ptyd_version: String,
        proto_min: u32,
        proto_max: u32,
        boot_id: String,
    },
    Welcome {
        proto: u32,
        sessions: usize,
    },
    Refused {
        code: String,
        detail: String,
    },
    Evicted,
    Spawned {
        sid: String,
        pid: i32,
        /// The child's start time in clock ticks since boot (`/proc/<pid>/stat`
        /// field 22, Linux), read while ptyd (its parent) still holds it: a
        /// later check can tell this process from a reused pid. `None` where
        /// there's no procfs, and from a ptyd older than the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<u64>,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    Ok,
    Error {
        code: String,
        detail: String,
    },
    Pgrp {
        pgid: Option<i32>,
    },
    Pong {
        sessions: usize,
        owner_since: Option<u64>,
        /// ptyd's own `PR_GET_DUMPABLE` (Linux; `None` elsewhere),
        /// reported by ptyd itself so a check never needs another process's
        /// `/proc` (hidden under systemd's `ProtectProc=invisible`). Additive.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dumpable: Option<bool>,
        /// The NAMES of ptyd's environment variables (never values).
        /// Additive.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env_keys: Vec<String>,
    },
    Attached {
        start: u64,
        end: u64,
    },
    // Events (no id).
    Exited {
        sid: String,
        code: Option<i32>,
        signal: Option<i32>,
        at: u64,
    },
    Overrun {
        sid: String,
        lost_bytes: u64,
    },
    OrphanWarning {
        seconds_left: u64,
    },
}

/// Envelope: an optional request id beside the tagged body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame<T> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(flatten)]
    pub body: T,
}

impl<T> Frame<T> {
    pub fn new(id: Option<u64>, body: T) -> Self {
        Frame { id, body }
    }
}

/// Encode one frame (length prefix + JSON).
pub fn encode<T: Serialize>(v: &T) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(v).map_err(io::Error::other)?;
    if json.len() > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame_too_large"));
    }
    let mut out = Vec::with_capacity(4 + json.len());
    out.extend_from_slice(&(json.len() as u32).to_be_bytes());
    out.extend_from_slice(&json);
    Ok(out)
}

/// Blocking write of one frame.
pub fn write_frame<W: Write, T: Serialize>(w: &mut W, v: &T) -> io::Result<()> {
    w.write_all(&encode(v)?)
}

/// Blocking read of one frame.
pub fn read_frame<R: Read, T: DeserializeOwned>(r: &mut R) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame_too_large"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Errors from [`FrameDecoder::next_frame`].
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    TooLarge,
}

/// Incremental decoder for non-blocking sockets.
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete frame's JSON bytes, if one is buffered.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len > MAX_FRAME {
            return Err(FrameError::TooLarge);
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let frame = self.buf[4..4 + len].to_vec();
        self.buf.drain(..4 + len);
        Ok(Some(frame))
    }

    /// Bytes buffered past the last complete frame (raw data after `attach`).
    pub fn take_rest(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_wire_shape_is_tagged_with_id_beside_it() {
        let f = Frame::new(Some(7), Request::Resize { sid: "s1".into(), cols: 80, rows: 24 });
        let v: serde_json::Value = serde_json::to_value(&f).unwrap();
        assert_eq!(v, serde_json::json!({"id":7,"t":"resize","sid":"s1","cols":80,"rows":24}));
        let back: Frame<Request> = serde_json::from_value(v).unwrap();
        assert_eq!(back, f);
    }

    #[test]
    fn event_has_no_id_and_state_shapes_match_the_wire_format() {
        let f = Frame::new(None, Reply::Exited { sid: "a".into(), code: Some(0), signal: None, at: 5 });
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v, serde_json::json!({"t":"exited","sid":"a","code":0,"signal":null,"at":5}));
        assert_eq!(serde_json::to_value(SessionState::Running).unwrap(), serde_json::json!("running"));
        assert_eq!(
            serde_json::to_value(SessionState::Exited { code: None, signal: Some(9), at: 1 }).unwrap(),
            serde_json::json!({"exited":{"code":null,"signal":9,"at":1}})
        );
    }

    #[test]
    fn versions_parse_and_order() {
        assert_eq!(parse_version("0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version(" 1.10.3-rc1 "), Some((1, 10, 3)));
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        for bad in ["", "1", "1.2", "1.2.3.4", "a.b.c", "1..2"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_older_owners_spawn_holds_nothing_and_a_new_one_says_so_only_when_asked() {
        let old = r#"{"id":3,"t":"spawn","sid":"s","argv":["/bin/sh"],"env":[],"cwd":null,"cols":80,"rows":24,"meta":null}"#;
        match serde_json::from_str::<Frame<Request>>(old).unwrap().body {
            Request::Spawn { hold_pty, .. } => assert!(!hold_pty, "absent: no hold, as before"),
            other => panic!("{other:?}"),
        }
        let spawn = |hold_pty| Request::Spawn { sid: "s".into(), argv: vec![], env: vec![], cwd: None, cols: 1, rows: 1, ring_bytes: None, meta: serde_json::Value::Null, hold_pty };
        let off = serde_json::to_value(Frame::new(Some(1), spawn(false))).unwrap();
        assert!(off.get("hold_pty").is_none(), "an unheld spawn is the bytes an older ptyd always read: {off}");
        let on = serde_json::to_value(Frame::new(Some(1), spawn(true))).unwrap();
        assert_eq!(on["hold_pty"], true);
        let r = serde_json::to_value(Frame::new(Some(2), Request::ReleasePty { sid: "s".into() })).unwrap();
        assert_eq!(r, serde_json::json!({"id":2,"t":"release_pty","sid":"s"}));
        assert_eq!(held_pty_name("s"), "pty:s");
    }

    #[test]
    fn only_a_ptyd_from_hold_pty_since_holds_a_pty() {
        assert!(holds_pty(HOLD_PTY_SINCE) && holds_pty("0.3.1") && holds_pty("1.0.0"));
        for v in ["0.2.0", "0.1.0", "0.2.9-rc1", "", "x"] {
            assert!(!holds_pty(v), "{v}");
        }
        assert!(holds_pty(PTYD_VERSION), "this build holds");
    }

    #[test]
    fn unknown_t_does_not_parse_as_a_request() {
        let r: Result<Frame<Request>, _> = serde_json::from_str(r#"{"id":1,"t":"nope"}"#);
        assert!(r.is_err());
    }

    #[test]
    fn decoder_splits_frames_and_rejects_oversize() {
        let mut d = FrameDecoder::default();
        let a = encode(&Frame::new(Some(1), Request::Ping)).unwrap();
        let b = encode(&Frame::new(Some(2), Request::List)).unwrap();
        let mut both = a.clone();
        both.extend_from_slice(&b);
        d.push(&both[..3]);
        assert_eq!(d.next_frame(), Ok(None));
        d.push(&both[3..]);
        assert_eq!(d.next_frame().unwrap().unwrap(), a[4..].to_vec());
        assert_eq!(d.next_frame().unwrap().unwrap(), b[4..].to_vec());
        assert_eq!(d.next_frame(), Ok(None));
        let mut big = FrameDecoder::default();
        big.push(&((MAX_FRAME as u32) + 1).to_be_bytes());
        assert_eq!(big.next_frame(), Err(FrameError::TooLarge));
    }
}
