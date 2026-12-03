//! Compute pool microVM jobs: the wire between `k2-node` on a pool host and
//! `k2-guest` inside the job's VM (`prd-compute-pool-v1` §7.2), carried
//! over the VM's vsock stream.
//!
//! **The guest is untrusted.** It runs a stranger's code as root, so every
//! byte it sends is hostile until checked. This crate is what k2-node (an
//! unprivileged process) uses to read it; nothing on the host's root side
//! ever parses guest bytes. The rules:
//!
//! - A frame is `len: u32 big-endian` (the payload's length), `kind: u8`,
//!   then the payload. A payload is at most [`FRAME_MAX`]; a longer `len` is
//!   refused from the header alone, before any of the payload is buffered.
//! - Each direction has its own kinds ([`HostFrame`], [`GuestFrame`]): a
//!   host kind arriving from the guest is refused, and the other way round.
//! - Control payloads are JSON into structs with `deny_unknown_fields`,
//!   then [`Check`]ed for bounds. Data payloads (output, source, artifact
//!   chunks) are raw bytes.
//! - [`GuestSession`] holds the order: `Ready` first, then `Out`/`Stats`
//!   while the command runs, then its artifacts one at a time, then one
//!   `Exit`, which is always the last frame (or `Fail` instead). Anything
//!   out of order, past a cap, or after the end ends the session with a
//!   [`ProtoError`]. Caps are per job ([`Caps`]).
//! - What the guest reports about itself (`Stats`, `Exit`) reaches the
//!   host only inside [`Untrusted`], so billing and limits can't take it
//!   by mistake.
//! - [`check_guest_stream`] is the whole host-side decode as one pure
//!   function: the fuzz target (`fuzz/`) calls exactly it.
//!
//! Built to run in the per-VM worker (Steward, 12-03): a process that holds
//! no node key and no other job's state, so nothing here reaches either.
//! - Nothing here panics on any input, allocates past what was asked for
//!   within the caps, or follows a path: artifact names are only checked
//!   ([`check_artifact_name`]); k2-node opens them under the job's own dir.
//!
//! No I/O and no clocks: deadlines on reads belong to the caller.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// The protocol version both ends say in `Hello` / `Ready`.
pub const PROTO: u32 = 1;

/// The largest payload of one frame (the header is extra).
pub const FRAME_MAX: usize = 1 << 20;
/// Header bytes: the u32 length and the u8 kind.
pub const HEADER_LEN: usize = 5;
/// The most one [`Decoder::push`] takes (one socket read).
pub const PUSH_MAX: usize = HEADER_LEN + FRAME_MAX;
/// The most memory a [`Decoder`] ever holds ([`Decoder::held`]).
pub const HELD_MAX: usize = 2 * (HEADER_LEN + FRAME_MAX);
/// A drained [`Decoder`] gives back memory above this, so one big frame
/// doesn't pin [`HELD_MAX`] for the rest of a job (Steward, 12-03).
pub const KEEP_IDLE: usize = 64 * 1024;

// Bounds on control fields (checked after decode).
pub const ARGV_MAX: usize = 1024;
pub const ARG_MAX: usize = 128 * 1024;
pub const ENV_MAX: usize = 1024;
pub const ENV_KEY_MAX: usize = 256;
pub const ENV_VALUE_MAX: usize = 128 * 1024;
pub const CWD_MAX: usize = 4096;
pub const VERSION_MAX: usize = 64;
pub const MESSAGE_MAX: usize = 4096;
pub const CODE_MAX: usize = 64;
pub const NAME_MAX: usize = 1024;
pub const NAME_COMPONENT_MAX: usize = 255;

/// Output stream ids in an `Out` frame's first byte.
pub const STDOUT: u8 = 1;
pub const STDERR: u8 = 2;

// ---------------------------------------------------------------- kinds

mod kind {
    // host -> guest
    pub const HELLO: u8 = 0x01;
    pub const START: u8 = 0x02;
    pub const SECRETS: u8 = 0x03;
    pub const SOURCE_CHUNK: u8 = 0x04;
    pub const SOURCE_END: u8 = 0x05;
    pub const RUN: u8 = 0x06;
    pub const CANCEL: u8 = 0x07;
    // guest -> host
    pub const READY: u8 = 0x41;
    pub const OUT: u8 = 0x42;
    pub const STATS: u8 = 0x43;
    pub const EXIT: u8 = 0x44;
    pub const ARTIFACT_START: u8 = 0x45;
    pub const ARTIFACT_CHUNK: u8 = 0x46;
    pub const ARTIFACT_END: u8 = 0x47;
    pub const FAIL: u8 = 0x49;
}

// ------------------------------------------------------------- payloads

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub proto: u32,
}

/// What to run. Sent once, after `Hello`; the source follows, then `Run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Relative to the unpacked source; empty = its top.
    pub cwd: String,
    /// The guest stops the command after this many seconds (the host's
    /// unit has its own, larger limit).
    pub timeout_secs: u64,
    /// A `Secrets` frame follows before `Run`.
    pub secrets: bool,
}

/// Opened on the host, in memory; the guest puts them in the command's
/// environment only, never on disk.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Secrets {
    pub env: Vec<(String, String)>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("Secrets")
            .field("names", &names)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ready {
    pub proto: u32,
    pub guest_version: String,
}

/// The guest's own view of the job. **Untrusted**: shown as the guest's
/// report, never used for billing or limits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stats {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_rss_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_used_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    /// The guest kernel's OOM killer ended the command.
    #[serde(default)]
    pub oom_in_guest: bool,
    /// The guest's own timeout stopped it.
    #[serde(default)]
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactStart {
    /// Relative, `/`-separated; see [`check_artifact_name`].
    pub name: String,
    /// Exact byte count the chunks will add up to.
    pub size: u64,
}

/// The guest couldn't set up or run the job (before or instead of `Exit`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fail {
    pub code: String,
    pub message: String,
}

// --------------------------------------------------------------- frames

/// Host to guest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostFrame {
    Hello(Hello),
    Start(Start),
    Secrets(Secrets),
    SourceChunk(Vec<u8>),
    SourceEnd,
    Run,
    Cancel,
}

/// Guest to host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestFrame {
    Ready(Ready),
    /// Stream ([`STDOUT`] / [`STDERR`]) and bytes.
    Out(u8, Vec<u8>),
    Stats(Stats),
    Exit(Exit),
    ArtifactStart(ArtifactStart),
    ArtifactChunk(Vec<u8>),
    ArtifactEnd,
    Fail(Fail),
}

// --------------------------------------------------------------- errors

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    /// `len` in a header is over [`FRAME_MAX`].
    TooLarge(u64),
    /// A kind this direction doesn't send (or no one does).
    UnknownKind(u8),
    /// The payload isn't what the kind says (bad JSON, unknown field,
    /// missing field, a data frame's own rule).
    BadPayload(u8, String),
    /// A field past its bound.
    Bound(&'static str),
    /// The stream ended inside a frame.
    Truncated,
    /// A frame in the wrong place (see [`GuestSession`]).
    Order(&'static str),
    /// A per-job cap ([`Caps`]).
    Cap(&'static str),
    /// An artifact name that isn't a plain relative path.
    Name(&'static str),
    /// `Hello` / `Ready` with another [`PROTO`].
    Version(u32),
}

impl std::fmt::Display for ProtoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtoError::TooLarge(n) => {
                write!(f, "frame of {n} bytes is over the {FRAME_MAX}-byte limit")
            }
            ProtoError::UnknownKind(k) => write!(f, "frame kind 0x{k:02x} isn't allowed here"),
            ProtoError::BadPayload(k, why) => {
                write!(f, "frame kind 0x{k:02x} has a bad payload: {why}")
            }
            ProtoError::Bound(what) => write!(f, "{what} is over its limit"),
            ProtoError::Truncated => write!(f, "the stream ended inside a frame"),
            ProtoError::Order(why) => write!(f, "frame out of order: {why}"),
            ProtoError::Cap(what) => write!(f, "job cap reached: {what}"),
            ProtoError::Name(why) => write!(f, "bad artifact name: {why}"),
            ProtoError::Version(v) => write!(f, "protocol {v}, this end speaks {PROTO}"),
        }
    }
}

impl std::error::Error for ProtoError {}

// ---------------------------------------------------------------- check

/// Bounds a decoded control payload must meet.
pub trait Check {
    fn check(&self) -> Result<(), ProtoError>;
}

fn check_pairs(v: &[(String, String)], what: &'static str) -> Result<(), ProtoError> {
    if v.len() > ENV_MAX {
        return Err(ProtoError::Bound(what));
    }
    for (k, val) in v {
        if k.is_empty()
            || k.len() > ENV_KEY_MAX
            || k.contains(['=', '\0'])
            || val.len() > ENV_VALUE_MAX
            || val.contains('\0')
        {
            return Err(ProtoError::Bound(what));
        }
    }
    Ok(())
}

impl Check for Hello {
    fn check(&self) -> Result<(), ProtoError> {
        if self.proto != PROTO {
            return Err(ProtoError::Version(self.proto));
        }
        Ok(())
    }
}

impl Check for Start {
    fn check(&self) -> Result<(), ProtoError> {
        if self.argv.is_empty() || self.argv.len() > ARGV_MAX {
            return Err(ProtoError::Bound("argv"));
        }
        if self
            .argv
            .iter()
            .any(|a| a.len() > ARG_MAX || a.contains('\0'))
        {
            return Err(ProtoError::Bound("argv"));
        }
        check_pairs(&self.env, "env")?;
        if self.cwd.len() > CWD_MAX || self.cwd.contains('\0') {
            return Err(ProtoError::Bound("cwd"));
        }
        if !self.cwd.is_empty() {
            check_relative(&self.cwd, CWD_MAX).map_err(|_| ProtoError::Bound("cwd"))?;
        }
        Ok(())
    }
}

impl Check for Secrets {
    fn check(&self) -> Result<(), ProtoError> {
        check_pairs(&self.env, "secrets")
    }
}

impl Check for Ready {
    fn check(&self) -> Result<(), ProtoError> {
        if self.guest_version.len() > VERSION_MAX {
            return Err(ProtoError::Bound("guest_version"));
        }
        if self.proto != PROTO {
            return Err(ProtoError::Version(self.proto));
        }
        Ok(())
    }
}

impl Check for Stats {
    fn check(&self) -> Result<(), ProtoError> {
        Ok(())
    }
}

impl Check for Exit {
    fn check(&self) -> Result<(), ProtoError> {
        if self.code.is_none() && self.signal.is_none() && !self.timed_out && !self.oom_in_guest {
            return Err(ProtoError::Bound("exit: no code, signal or reason"));
        }
        Ok(())
    }
}

impl Check for ArtifactStart {
    fn check(&self) -> Result<(), ProtoError> {
        check_artifact_name(&self.name)
    }
}

impl Check for Fail {
    fn check(&self) -> Result<(), ProtoError> {
        if self.code.is_empty()
            || self.code.len() > CODE_MAX
            || !self
                .code
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
        {
            return Err(ProtoError::Bound("fail code"));
        }
        if self.message.len() > MESSAGE_MAX {
            return Err(ProtoError::Bound("fail message"));
        }
        Ok(())
    }
}

/// A relative, `/`-separated path of plain components: no empty, `.` or
/// `..` component, no leading `/`, no backslash, no NUL or other control
/// character, each component at most [`NAME_COMPONENT_MAX`] bytes.
fn check_relative(s: &str, max: usize) -> Result<(), &'static str> {
    if s.is_empty() {
        return Err("empty");
    }
    if s.len() > max {
        return Err("too long");
    }
    if s.starts_with('/') {
        return Err("absolute");
    }
    if s.chars().any(|c| c.is_control() || c == '\\') {
        return Err("control character or backslash");
    }
    for c in s.split('/') {
        if c.is_empty() {
            return Err("empty component");
        }
        if c == "." || c == ".." {
            return Err("dot component");
        }
        if c.len() > NAME_COMPONENT_MAX {
            return Err("component too long");
        }
    }
    Ok(())
}

/// The artifact name rule. k2-node still opens the result under the
/// job's artifact dir without following links; this only refuses names
/// that could mean anything else.
pub fn check_artifact_name(name: &str) -> Result<(), ProtoError> {
    check_relative(name, NAME_MAX).map_err(ProtoError::Name)
}

// --------------------------------------------------------------- encode

fn frame(kind: u8, payload: &[u8]) -> Result<Vec<u8>, ProtoError> {
    if payload.len() > FRAME_MAX {
        return Err(ProtoError::TooLarge(payload.len() as u64));
    }
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.push(kind);
    out.extend_from_slice(payload);
    Ok(out)
}

fn json<T: Serialize + Check>(kind: u8, v: &T) -> Result<Vec<u8>, ProtoError> {
    v.check()?;
    let p = serde_json::to_vec(v).map_err(|e| ProtoError::BadPayload(kind, e.to_string()))?;
    frame(kind, &p)
}

impl HostFrame {
    /// The frame's bytes. Refuses what the other end would refuse.
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        match self {
            HostFrame::Hello(v) => json(kind::HELLO, v),
            HostFrame::Start(v) => json(kind::START, v),
            HostFrame::Secrets(v) => json(kind::SECRETS, v),
            HostFrame::SourceChunk(b) => frame(kind::SOURCE_CHUNK, b),
            HostFrame::SourceEnd => frame(kind::SOURCE_END, &[]),
            HostFrame::Run => frame(kind::RUN, &[]),
            HostFrame::Cancel => frame(kind::CANCEL, &[]),
        }
    }
}

impl GuestFrame {
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        match self {
            GuestFrame::Ready(v) => json(kind::READY, v),
            GuestFrame::Out(stream, b) => {
                if *stream != STDOUT && *stream != STDERR {
                    return Err(ProtoError::BadPayload(kind::OUT, "stream".into()));
                }
                if b.len() + 1 > FRAME_MAX {
                    return Err(ProtoError::TooLarge(b.len() as u64 + 1));
                }
                let mut p = Vec::with_capacity(b.len() + 1);
                p.push(*stream);
                p.extend_from_slice(b);
                frame(kind::OUT, &p)
            }
            GuestFrame::Stats(v) => json(kind::STATS, v),
            GuestFrame::Exit(v) => json(kind::EXIT, v),
            GuestFrame::ArtifactStart(v) => json(kind::ARTIFACT_START, v),
            GuestFrame::ArtifactChunk(b) => frame(kind::ARTIFACT_CHUNK, b),
            GuestFrame::ArtifactEnd => frame(kind::ARTIFACT_END, &[]),
            GuestFrame::Fail(v) => json(kind::FAIL, v),
        }
    }
}

// --------------------------------------------------------------- decode

fn parse<T: for<'de> Deserialize<'de> + Check>(kind: u8, p: &[u8]) -> Result<T, ProtoError> {
    let v: T =
        serde_json::from_slice(p).map_err(|e| ProtoError::BadPayload(kind, e.to_string()))?;
    v.check()?;
    Ok(v)
}

fn empty(kind: u8, p: &[u8]) -> Result<(), ProtoError> {
    if p.is_empty() {
        Ok(())
    } else {
        Err(ProtoError::BadPayload(kind, "expected no payload".into()))
    }
}

/// One direction's frame set.
pub trait Direction: Sized {
    fn decode(kind: u8, payload: &[u8]) -> Result<Self, ProtoError>;
}

impl Direction for HostFrame {
    fn decode(k: u8, p: &[u8]) -> Result<Self, ProtoError> {
        Ok(match k {
            kind::HELLO => HostFrame::Hello(parse(k, p)?),
            kind::START => HostFrame::Start(parse(k, p)?),
            kind::SECRETS => HostFrame::Secrets(parse(k, p)?),
            kind::SOURCE_CHUNK => HostFrame::SourceChunk(p.to_vec()),
            kind::SOURCE_END => {
                empty(k, p)?;
                HostFrame::SourceEnd
            }
            kind::RUN => {
                empty(k, p)?;
                HostFrame::Run
            }
            kind::CANCEL => {
                empty(k, p)?;
                HostFrame::Cancel
            }
            other => return Err(ProtoError::UnknownKind(other)),
        })
    }
}

impl Direction for GuestFrame {
    fn decode(k: u8, p: &[u8]) -> Result<Self, ProtoError> {
        Ok(match k {
            kind::READY => GuestFrame::Ready(parse(k, p)?),
            kind::OUT => match p.split_first() {
                Some((&s, rest)) if s == STDOUT || s == STDERR => GuestFrame::Out(s, rest.to_vec()),
                _ => return Err(ProtoError::BadPayload(k, "stream".into())),
            },
            kind::STATS => GuestFrame::Stats(parse(k, p)?),
            kind::EXIT => GuestFrame::Exit(parse(k, p)?),
            kind::ARTIFACT_START => GuestFrame::ArtifactStart(parse(k, p)?),
            kind::ARTIFACT_CHUNK => GuestFrame::ArtifactChunk(p.to_vec()),
            kind::ARTIFACT_END => {
                empty(k, p)?;
                GuestFrame::ArtifactEnd
            }
            kind::FAIL => GuestFrame::Fail(parse(k, p)?),
            other => return Err(ProtoError::UnknownKind(other)),
        })
    }
}

/// One frame from the front of `buf`, pure: `Ok(None)` when `buf` doesn't
/// hold a whole frame yet, else the frame and the bytes it used. The length
/// is checked against [`FRAME_MAX`] from the header alone, before any of
/// the payload is looked at or copied.
pub fn read_frame<T: Direction>(buf: &[u8]) -> Result<Option<(T, usize)>, ProtoError> {
    if buf.len() < HEADER_LEN {
        return Ok(None);
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len > FRAME_MAX {
        return Err(ProtoError::TooLarge(len as u64));
    }
    let end = HEADER_LEN + len;
    if buf.len() < end {
        return Ok(None);
    }
    let f = T::decode(buf[4], &buf[HEADER_LEN..end])?;
    Ok(Some((f, end)))
}

/// Splits a byte stream into frames of one direction. Feed it what the
/// socket gives ([`Decoder::push`]) and take frames ([`Decoder::next`])
/// until it says `None`. It holds at most one frame's bytes plus what one
/// push added; an oversized header is refused before its payload arrives.
/// After any error the decoder is spent: every later call repeats it.
pub struct Decoder<T> {
    buf: Vec<u8>,
    start: usize,
    failed: Option<ProtoError>,
    _dir: std::marker::PhantomData<T>,
}

impl<T: Direction> Default for Decoder<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Direction> Decoder<T> {
    pub fn new() -> Self {
        Decoder {
            buf: Vec::new(),
            start: 0,
            failed: None,
            _dir: std::marker::PhantomData,
        }
    }

    /// Memory the decoder holds now (its buffer's capacity), never more
    /// than [`HELD_MAX`]; at most [`KEEP_IDLE`] once drained.
    pub fn held(&self) -> usize {
        self.buf.capacity()
    }

    /// Bytes waiting (a partial frame).
    pub fn pending(&self) -> usize {
        self.buf.len() - self.start
    }

    /// Add bytes read from the stream (at most [`PUSH_MAX`] at a time).
    /// Refuses (and spends the decoder) a bigger push, or one that would
    /// hold more than one maximal frame plus this push: the decoder never
    /// holds more than `2 × (HEADER_LEN + FRAME_MAX)`.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), ProtoError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if bytes.len() > PUSH_MAX {
            return self.fail(ProtoError::Cap("push larger than PUSH_MAX"));
        }
        if self.start > 0
            && (self.start >= self.buf.len() / 2
                || self.buf.len() + bytes.len() > self.buf.capacity())
        {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        if self.pending() > HEADER_LEN + FRAME_MAX {
            return self.fail(ProtoError::Cap("decoder backlog"));
        }
        // Grow exactly: the doubling growth of `extend` could otherwise
        // hold up to twice what is buffered.
        self.buf.reserve_exact(bytes.len());
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    /// The next whole frame, or `None` until more bytes come.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<T>, ProtoError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        match read_frame::<T>(&self.buf[self.start..]) {
            Ok(None) => Ok(None),
            Ok(Some((f, used))) => {
                self.start += used;
                if self.start == self.buf.len() {
                    self.buf.clear();
                    self.start = 0;
                    if self.buf.capacity() > KEEP_IDLE {
                        self.buf.shrink_to(KEEP_IDLE);
                    }
                }
                Ok(Some(f))
            }
            Err(e) => self.fail(e),
        }
    }

    /// The stream ended: an error if it ended inside a frame.
    pub fn finish(&mut self) -> Result<(), ProtoError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.pending() > 0 {
            return self.fail(ProtoError::Truncated);
        }
        Ok(())
    }

    fn fail<R>(&mut self, e: ProtoError) -> Result<R, ProtoError> {
        self.failed = Some(e.clone());
        self.buf = Vec::new();
        self.start = 0;
        Err(e)
    }
}

// -------------------------------------------------------------- session

/// Per-job limits on what the guest may send back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// stdout + stderr, all frames together.
    pub out_bytes: u64,
    pub artifacts: u32,
    /// All artifacts together.
    pub artifact_bytes: u64,
    pub stats_frames: u32,
}

impl Default for Caps {
    fn default() -> Self {
        Caps {
            out_bytes: 256 << 20,
            artifacts: 1000,
            artifact_bytes: 1 << 30,
            stats_frames: 10_000,
        }
    }
}

/// Something the guest says about itself: shown to people as the guest's
/// report, never used for billing, limits or placement. The only way in is
/// [`Untrusted::guest_claims`], so a reader has to say so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Untrusted<T>(T);

impl<T> Untrusted<T> {
    pub fn guest_claims(&self) -> &T {
        &self.0
    }
    pub fn into_guest_claims(self) -> T {
        self.0
    }
}

/// What a checked guest frame means for the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Ready {
        guest_version: String,
    },
    Out {
        stream: u8,
        bytes: Vec<u8>,
    },
    Stats(Untrusted<Stats>),
    ArtifactStart {
        name: String,
        size: u64,
    },
    ArtifactChunk(Vec<u8>),
    ArtifactEnd {
        name: String,
    },
    /// The last frame: the session is ended.
    Exit(Untrusted<Exit>),
    /// The guest gave up (instead of `Exit`): the session is ended.
    Fail(Fail),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    AwaitReady,
    Running,
    /// Artifacts have started: no more output or stats.
    Collecting,
    Artifact {
        name: String,
        left: u64,
    },
    Ended,
}

/// The host's view of one guest's frames: their order and the job's caps.
/// After `Exit`, `Fail` or any error the session is ended and refuses
/// everything.
#[derive(Debug, Clone)]
pub struct GuestSession {
    caps: Caps,
    state: State,
    out_bytes: u64,
    artifacts: u32,
    artifact_bytes: u64,
    stats: u32,
    names: std::collections::BTreeSet<String>,
}

impl GuestSession {
    pub fn new(caps: Caps) -> Self {
        GuestSession {
            caps,
            state: State::AwaitReady,
            out_bytes: 0,
            artifacts: 0,
            artifact_bytes: 0,
            stats: 0,
            names: Default::default(),
        }
    }

    pub fn ended(&self) -> bool {
        self.state == State::Ended
    }

    pub fn feed(&mut self, f: GuestFrame) -> Result<Event, ProtoError> {
        let state = std::mem::replace(&mut self.state, State::Ended);
        let (next, ev) = self.step(state, f)?;
        self.state = next;
        Ok(ev)
    }

    fn step(&mut self, state: State, f: GuestFrame) -> Result<(State, Event), ProtoError> {
        Ok(match (state, f) {
            (State::Ended, _) => return Err(ProtoError::Order("after the end")),
            (_, GuestFrame::Fail(x)) => (State::Ended, Event::Fail(x)),
            (State::AwaitReady, GuestFrame::Ready(r)) => (
                State::Running,
                Event::Ready {
                    guest_version: r.guest_version,
                },
            ),
            (State::AwaitReady, _) => return Err(ProtoError::Order("Ready must come first")),
            (_, GuestFrame::Ready(_)) => return Err(ProtoError::Order("Ready twice")),
            (State::Running, GuestFrame::Out(stream, bytes)) => {
                self.out_bytes = self.out_bytes.saturating_add(bytes.len() as u64);
                if self.out_bytes > self.caps.out_bytes {
                    return Err(ProtoError::Cap("output"));
                }
                (State::Running, Event::Out { stream, bytes })
            }
            (State::Running, GuestFrame::Stats(s)) => {
                self.stats += 1;
                if self.stats > self.caps.stats_frames {
                    return Err(ProtoError::Cap("stats frames"));
                }
                (State::Running, Event::Stats(Untrusted(s)))
            }
            (State::Running | State::Collecting, GuestFrame::Exit(x)) => {
                (State::Ended, Event::Exit(Untrusted(x)))
            }
            (State::Running | State::Collecting, GuestFrame::ArtifactStart(a)) => {
                if self.artifacts >= self.caps.artifacts {
                    return Err(ProtoError::Cap("artifact count"));
                }
                if !self.names.insert(a.name.clone()) {
                    return Err(ProtoError::Name("duplicate"));
                }
                let total = self.artifact_bytes.saturating_add(a.size);
                if total > self.caps.artifact_bytes {
                    return Err(ProtoError::Cap("artifact bytes"));
                }
                self.artifacts += 1;
                self.artifact_bytes = total;
                (
                    State::Artifact {
                        name: a.name.clone(),
                        left: a.size,
                    },
                    Event::ArtifactStart {
                        name: a.name,
                        size: a.size,
                    },
                )
            }
            (State::Collecting, _) => {
                return Err(ProtoError::Order(
                    "after artifacts start, only artifacts and Exit",
                ))
            }
            (State::Running, _) => {
                return Err(ProtoError::Order("artifact data outside an artifact"))
            }
            (State::Artifact { name, left }, GuestFrame::ArtifactChunk(b)) => {
                let n = b.len() as u64;
                if n > left {
                    return Err(ProtoError::Cap("artifact longer than its size"));
                }
                (
                    State::Artifact {
                        name,
                        left: left - n,
                    },
                    Event::ArtifactChunk(b),
                )
            }
            (State::Artifact { name, left: 0 }, GuestFrame::ArtifactEnd) => {
                (State::Collecting, Event::ArtifactEnd { name })
            }
            (State::Artifact { .. }, GuestFrame::ArtifactEnd) => {
                return Err(ProtoError::Order("artifact shorter than its size"))
            }
            (State::Artifact { .. }, _) => return Err(ProtoError::Order("inside an artifact")),
        })
    }
}

/// The host's whole decode of a guest stream, pure: frames in order
/// through a [`GuestSession`], stopping at the first error. The stream must
/// end exactly at the end (an `Exit` or `Fail`); anything after it, or a
/// partial frame, is an error. This is the fuzz entry point.
pub fn check_guest_stream(bytes: &[u8], caps: Caps) -> Result<Vec<Event>, ProtoError> {
    let mut s = GuestSession::new(caps);
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if s.ended() {
            return Err(ProtoError::Order("after the end"));
        }
        match read_frame::<GuestFrame>(&bytes[at..])? {
            None => return Err(ProtoError::Truncated),
            Some((f, used)) => {
                at += used;
                out.push(s.feed(f)?);
            }
        }
    }
    if !s.ended() {
        return Err(ProtoError::Truncated);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
