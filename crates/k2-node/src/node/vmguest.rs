//! A pool microVM job's guest session, the node's side (prd-compute-pool-v1
//! S2, runner step 3a).
//!
//! The node talks to the job's guest over its channel to the VM's frame
//! worker (`vmworker`): root accepted the guest's vsock dial and started the
//! worker with the guest's stream and the node's channel. The node sends the
//! job (host frames) and reads what the guest reports (guest frames).
//!
//! **Guest-derived bytes.** The worker relays only frames it decoded and
//! checked, re-encoded. The node trusts none of that: every byte it reads
//! goes through [`GuestReader`] (section 1 below), the node's own bounded
//! [`Decoder`] and its own [`GuestSession`] under the node's own caps
//! ([`node_caps`]). A hijacked worker can't send the node a frame that is
//! malformed, out of order or past one job's caps without the session
//! ending. What the guest says about itself (`Stats`, `Exit`) stays inside
//! [`Untrusted`]: shown as the guest's report, never used for billing or
//! limits.
//!
//! First cut (K2 m_TxiKb9cwQp): no secrets frame (a `Start` asking for one
//! is refused before a byte is written) and no artifacts (the node's caps
//! allow none, so a guest that sends one ends its session).
//!
//! Not wired into the run path yet (step 3b); nothing calls this outside its
//! tests.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use k2_guest_proto::{Caps, Check, Decoder, Event, Exit, Fail, GuestFrame, GuestSession, Hello, HostFrame, ProtoError, Start, Stats, Untrusted, PROTO, PUSH_MAX};

// ── 1. Guest-derived bytes: the parse and the node's caps ─────────────

/// The most stats frames one job may send (the guest's own report; it only
/// feeds a display).
pub const STATS_FRAMES_MAX: u32 = 10_000;

/// The node's own caps for one VM job, checked here whatever the worker
/// checked: output up to the job's log cap (never above the protocol's
/// default), no artifacts (first cut), bounded stats. Never wider than
/// [`Caps::default`].
pub fn node_caps(log_cap_bytes: u64) -> Caps {
    let d = Caps::default();
    Caps { out_bytes: log_cap_bytes.min(d.out_bytes), artifacts: 0, artifact_bytes: 0, stats_frames: STATS_FRAMES_MAX.min(d.stats_frames) }
}

/// Every byte the node reads from the worker goes through here: the
/// node's own [`Decoder`] (frame length checked from the header before
/// any payload is held; kinds of the guest's direction only; control
/// payloads parsed strictly and bounds-checked), then the node's own
/// [`GuestSession`] (order, the caps from [`node_caps`]). After any error
/// it is spent. It stops at the session's end: bytes after `Exit` or
/// `Fail` are never parsed.
pub struct GuestReader {
    dec: Decoder<GuestFrame>,
    session: GuestSession,
    /// The first error: every later push repeats it.
    failed: Option<ProtoError>,
}

impl GuestReader {
    pub fn new(caps: Caps) -> Self {
        GuestReader { dec: Decoder::new(), session: GuestSession::new(caps), failed: None }
    }

    /// One read's bytes (at most [`PUSH_MAX`]): the checked events they
    /// complete, in order. The last is `Exit` or `Fail` when the session
    /// ended; nothing after it is looked at. After an error, from the
    /// decoder or the session, every push repeats it and yields nothing.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Event>, ProtoError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.session.ended() {
            return Ok(vec![]);
        }
        let r = self.push_checked(bytes);
        if let Err(e) = &r {
            self.failed = Some(e.clone());
        }
        r
    }

    fn push_checked(&mut self, bytes: &[u8]) -> Result<Vec<Event>, ProtoError> {
        self.dec.push(bytes)?;
        let mut out = Vec::new();
        while let Some(f) = self.dec.next()? {
            let ev = self.session.feed(f)?;
            let end = matches!(ev, Event::Exit(_) | Event::Fail(_));
            out.push(ev);
            if end {
                break;
            }
        }
        Ok(out)
    }

    /// The stream closed before the session ended: why it's broken.
    pub fn closed(&mut self) -> ProtoError {
        if let Some(e) = &self.failed {
            return e.clone();
        }
        match self.dec.finish() {
            Err(e) => e,
            Ok(()) => ProtoError::Order("the stream ended before Exit or Fail"),
        }
    }

    pub fn ended(&self) -> bool {
        self.session.ended()
    }
}

// ── 2. The host side: what the node sends ─────────────────────────────

/// Source bytes per frame (well under the protocol's 1 MiB frame).
pub const SOURCE_CHUNK: usize = 256 * 1024;

/// Refusal codes before anything is sent, and why a send stopped.
pub mod codes {
    /// The job asks for a secrets frame; not in the first cut.
    pub const VM_SECRETS_UNSUPPORTED: &str = "vm_secrets_unsupported";
    /// The job's `Start` is past the protocol's bounds, or too big for a
    /// frame.
    pub const VM_START_BAD: &str = "vm_start_bad";
    /// The worker stopped reading and the job's deadline passed.
    pub const VM_GUEST_TIMEOUT: &str = "vm_guest_timeout";
    /// The job was cancelled during the send.
    pub const VM_CANCELLED: &str = "vm_cancelled";
}

/// Send the job: `Hello`, `Start`, the source as chunks, `SourceEnd`,
/// `Run`. Every control frame is encoded before the first byte is
/// written, so a refused `Start` (secrets, bounds, too big for a frame)
/// writes nothing. Over the worker's channel use [`send_job_until`], which
/// bounds the writes.
pub fn send_job(w: &mut impl Write, start: &Start, source: &mut impl Read) -> Result<(), (&'static str, String)> {
    if start.secrets {
        return Err((codes::VM_SECRETS_UNSUPPORTED, "secret env isn't offered for pool microVM jobs yet".into()));
    }
    let bad = |e: ProtoError| (codes::VM_START_BAD, e.to_string());
    start.check().map_err(bad)?;
    let hello = HostFrame::Hello(Hello { proto: PROTO }).encode().map_err(bad)?;
    let start_f = HostFrame::Start(start.clone()).encode().map_err(bad)?;
    let end = [HostFrame::SourceEnd.encode().map_err(bad)?, HostFrame::Run.encode().map_err(bad)?].concat();
    let io = |e: std::io::Error| ("vm_guest_io", format!("send to the guest: {e}"));
    w.write_all(&hello).map_err(io)?;
    w.write_all(&start_f).map_err(io)?;
    let mut buf = vec![0u8; SOURCE_CHUNK];
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(("vm_source", format!("read the job's source: {e}"))),
        };
        let chunk = HostFrame::SourceChunk(buf[..n].to_vec()).encode().map_err(|e| ("vm_guest_io", e.to_string()))?;
        w.write_all(&chunk).map_err(io)?;
    }
    w.write_all(&end).map_err(io)?;
    w.flush().map_err(io)
}

/// Ask the guest to stop the command (it still ends with `Exit`). Over
/// the worker's channel use [`send_cancel_until`].
pub fn send_cancel(w: &mut impl Write) -> std::io::Result<()> {
    w.write_all(&HostFrame::Cancel.encode().map_err(|e| std::io::Error::other(e.to_string()))?)
}

/// Writes to the worker's channel that stop at `deadline` or when
/// `cancel` is set: a worker that stops reading can't hold the node past
/// the job's time, and a cancel interrupts a send. Each write waits at
/// most 200 ms at a time before it looks again.
pub struct GuestWriter<'a> {
    s: &'a UnixStream,
    deadline: Instant,
    cancel: Option<&'a AtomicBool>,
    /// Why the last write stopped, if it was the deadline or a cancel.
    stopped: Option<&'static str>,
}

impl<'a> GuestWriter<'a> {
    pub fn new(s: &'a UnixStream, deadline: Instant, cancel: Option<&'a AtomicBool>) -> Self {
        GuestWriter { s, deadline, cancel, stopped: None }
    }
}

impl Write for GuestWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        loop {
            if self.cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                self.stopped = Some(codes::VM_CANCELLED);
                return Err(std::io::Error::other("cancelled"));
            }
            let now = Instant::now();
            if now >= self.deadline {
                self.stopped = Some(codes::VM_GUEST_TIMEOUT);
                return Err(std::io::Error::new(ErrorKind::TimedOut, "the job's deadline passed during the send"));
            }
            timeout_set(self.s.set_write_timeout(Some((self.deadline - now).min(POLL))))?;
            match (&mut &*self.s).write(buf) {
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => continue,
                r => return r,
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// [`send_job`] over the worker's channel, bounded by the job's
/// `deadline` and interrupted by `cancel`.
pub fn send_job_until(s: &UnixStream, deadline: Instant, cancel: &AtomicBool, start: &Start, source: &mut impl Read) -> Result<(), (&'static str, String)> {
    let mut w = GuestWriter::new(s, deadline, Some(cancel));
    send_job(&mut w, start, source).map_err(|(code, why)| (w.stopped.unwrap_or(code), why))
}

/// [`send_cancel`] over the worker's channel, bounded by `deadline` (a
/// cancel is itself the reason, so it isn't interruptible).
pub fn send_cancel_until(s: &UnixStream, deadline: Instant) -> Result<(), (&'static str, String)> {
    let mut w = GuestWriter::new(s, deadline, None);
    send_cancel(&mut w).map_err(|e| (w.stopped.unwrap_or("vm_guest_io"), e.to_string()))
}

// ── 3. The read loop ──────────────────────────────────────────────────

/// Where checked guest events go (the job's log, in step 3b). `out` is
/// never called with empty bytes. A sink must count what it stores, its
/// own record overhead included, against the job's log cap: the session
/// counts only payload bytes. `guest_version` is the guest's text: strip
/// control characters before showing it anywhere but the job's log.
pub trait Sink {
    fn ready(&mut self, guest_version: &str);
    fn out(&mut self, stream: u8, bytes: &[u8]);
    fn stats(&mut self, stats: &Untrusted<Stats>);
}

/// How a guest session ended.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// The guest's `Exit`: its claim only.
    Exit(Untrusted<Exit>),
    /// The guest gave up.
    Fail(Fail),
    /// The stream broke the protocol, broke a cap, or closed early.
    Broken(ProtoError),
    /// Reading failed.
    Io(String),
    /// The deadline passed first.
    TimedOut,
    /// The caller cancelled.
    Cancelled,
}

/// Bytes per read (one [`GuestReader::push`]).
const READ_CHUNK: usize = 64 * 1024;
/// How often the loop looks at `cancel` while the guest is quiet.
const POLL: Duration = Duration::from_millis(200);

/// A socket timeout's result. macOS refuses `SO_RCVTIMEO`/`SO_SNDTIMEO`
/// with EINVAL once the peer has closed; the read or write that follows
/// sees the close itself (the end of the stream, or a broken pipe), and
/// can't block on a closed peer, so that one isn't an error here.
fn timeout_set(r: std::io::Result<()>) -> std::io::Result<()> {
    match r {
        Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        r => r,
    }
}

/// Read the guest's session from the worker's channel until it ends, the
/// `deadline` passes or `cancel` is set. Checked events go to `sink`.
pub fn read_guest(s: &mut UnixStream, caps: Caps, deadline: Instant, cancel: &AtomicBool, sink: &mut dyn Sink) -> End {
    const _: () = assert!(READ_CHUNK <= PUSH_MAX);
    let mut g = GuestReader::new(caps);
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return End::Cancelled;
        }
        let now = Instant::now();
        if now >= deadline {
            return End::TimedOut;
        }
        if let Err(e) = timeout_set(s.set_read_timeout(Some((deadline - now).min(POLL)))) {
            return End::Io(e.to_string());
        }
        let n = match s.read(&mut buf) {
            Ok(0) => return End::Broken(g.closed()),
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => continue,
            Err(e) => return End::Io(e.to_string()),
        };
        let events = match g.push(&buf[..n]) {
            Ok(v) => v,
            Err(e) => return End::Broken(e),
        };
        for ev in events {
            match ev {
                Event::Ready { guest_version } => sink.ready(&guest_version),
                // Empty output reaches no sink: it counts nothing against
                // the cap, so it mustn't cost a stored record either. A
                // sink counts what it stores, record overhead included
                // (3b), so tiny frames can't grow the log past the cap.
                Event::Out { bytes, .. } if bytes.is_empty() => {}
                Event::Out { stream, bytes } => sink.out(stream, &bytes),
                Event::Stats(st) => sink.stats(&st),
                Event::Exit(x) => return End::Exit(x),
                Event::Fail(f) => return End::Fail(f),
                // The node's caps allow no artifact, so the session ends
                // at an ArtifactStart; these can't come.
                Event::ArtifactStart { .. } | Event::ArtifactChunk(_) | Event::ArtifactEnd { .. } => return End::Broken(ProtoError::Cap("artifact count")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_guest_proto::{ArtifactStart, Ready, FRAME_MAX, STDERR, STDOUT};

    fn ready() -> GuestFrame {
        GuestFrame::Ready(Ready { proto: PROTO, guest_version: "0.47.2".into() })
    }

    fn exit(code: i32) -> GuestFrame {
        GuestFrame::Exit(Exit { code: Some(code), signal: None, oom_in_guest: false, timed_out: false })
    }

    fn bytes(frames: &[GuestFrame]) -> Vec<u8> {
        frames.iter().flat_map(|f| f.encode().unwrap()).collect()
    }

    fn header(len: u32, kind: u8) -> Vec<u8> {
        let mut h = len.to_be_bytes().to_vec();
        h.push(kind);
        h
    }

    /// The kind byte k2-guest-proto gives the first frame's kind.
    fn kinds(frames: &[GuestFrame]) -> u8 {
        frames[0].encode().unwrap()[4]
    }

    fn kind_out() -> u8 {
        kinds(&[GuestFrame::Out(STDOUT, vec![])])
    }

    fn all(caps: Caps, b: &[u8]) -> Result<Vec<Event>, ProtoError> {
        let mut g = GuestReader::new(caps);
        let mut out = Vec::new();
        for c in b.chunks(PUSH_MAX) {
            out.extend(g.push(c)?);
        }
        Ok(out)
    }

    // ── section 1: the parse ──

    #[test]
    fn parse_a_clean_session_gives_checked_events_in_order() {
        let b = bytes(&[ready(), GuestFrame::Out(STDOUT, b"hi\n".to_vec()), GuestFrame::Stats(Stats { cpu_ms: Some(5), ..Default::default() }), GuestFrame::Out(STDERR, b"warn\n".to_vec()), exit(0)]);
        let ev = all(node_caps(1 << 20), &b).unwrap();
        assert_eq!(ev.len(), 5);
        assert!(matches!(&ev[0], Event::Ready { guest_version } if guest_version == "0.47.2"));
        assert!(matches!(&ev[1], Event::Out { stream: STDOUT, bytes } if bytes == b"hi\n"));
        assert!(matches!(&ev[2], Event::Stats(s) if s.guest_claims().cpu_ms == Some(5)));
        assert!(matches!(&ev[4], Event::Exit(x) if x.guest_claims().code == Some(0)));
    }

    /// The same bytes in any split give the same events (a read can end
    /// anywhere, even inside a header).
    #[test]
    fn parse_is_the_same_byte_by_byte() {
        let b = bytes(&[ready(), GuestFrame::Out(STDOUT, vec![7u8; 3000]), exit(3)]);
        let whole = all(node_caps(1 << 20), &b).unwrap();
        let mut g = GuestReader::new(node_caps(1 << 20));
        let mut one = Vec::new();
        for x in &b {
            one.extend(g.push(std::slice::from_ref(x)).unwrap());
        }
        assert_eq!(one, whole);
        let mut g = GuestReader::new(node_caps(1 << 20));
        let mut odd = Vec::new();
        for c in b.chunks(7) {
            odd.extend(g.push(c).unwrap());
        }
        assert_eq!(odd, whole);
    }

    /// A header claiming more than a frame may hold is refused from the
    /// header alone, before any payload is buffered.
    #[test]
    fn parse_refuses_an_oversized_header_before_its_payload() {
        let mut g = GuestReader::new(node_caps(1 << 20));
        g.push(&bytes(&[ready()])).unwrap();
        let e = g.push(&header(FRAME_MAX as u32 + 1, kind_out())).unwrap_err();
        assert_eq!(e, ProtoError::TooLarge(FRAME_MAX as u64 + 1));
        assert!(g.push(&bytes(&[exit(0)])).is_err(), "spent after an error");
    }

    #[test]
    fn parse_refuses_malformed_and_foreign_frames() {
        let r = bytes(&[ready()]);
        let host_start = HostFrame::Run.encode().unwrap();
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("a host kind from the guest", [r.clone(), host_start].concat()),
            ("an unknown kind", [r.clone(), header(0, 0x7f)].concat()),
            ("an Out with no stream byte", [r.clone(), header(0, kinds(&[GuestFrame::Out(STDOUT, vec![])]))].concat()),
            ("an Out on stream 9", [r.clone(), header(2, kinds(&[GuestFrame::Out(STDOUT, vec![])])), vec![9, b'x']].concat()),
            ("Exit with an unknown field", [r.clone(), json_frame(&[exit(0)], br#"{"code":0,"root":true}"#)].concat()),
            ("Exit with nothing in it", [r.clone(), json_frame(&[exit(0)], b"{}")].concat()),
            ("Ready from another protocol", json_frame(&[ready()], br#"{"proto":99,"guest_version":"x"}"#)),
            ("Ready with an overlong version", json_frame(&[ready()], format!(r#"{{"proto":1,"guest_version":"{}"}}"#, "v".repeat(65)).as_bytes())),
            ("Exit before Ready", bytes(&[exit(0)])),
            ("Ready twice", bytes(&[ready(), ready()])),
            ("Stats as bad JSON", [r.clone(), json_frame(&[GuestFrame::Stats(Stats::default())], b"{")].concat()),
        ];
        for (what, b) in cases {
            assert!(all(node_caps(1 << 20), &b).is_err(), "{what}");
        }
    }

    fn json_frame(like: &[GuestFrame], payload: &[u8]) -> Vec<u8> {
        [header(payload.len() as u32, kinds(like)), payload.to_vec()].concat()
    }

    /// A session error (order, cap) spends the reader just as a decoder
    /// error does: the same error again, no events.
    #[test]
    fn parse_a_session_error_spends_the_reader() {
        let mut g = GuestReader::new(node_caps(1 << 20));
        let e = g.push(&bytes(&[exit(0)])).unwrap_err();
        assert_eq!(e, ProtoError::Order("Ready must come first"));
        assert_eq!(g.push(&bytes(&[ready(), exit(0)])).unwrap_err(), e);
        assert_eq!(g.closed(), e);
    }

    /// Bytes after the end are never parsed: not even an oversized header.
    #[test]
    fn parse_stops_at_the_end_frame() {
        let b = [bytes(&[ready(), exit(1)]), header(u32::MAX, 0xff)].concat();
        let mut g = GuestReader::new(node_caps(1 << 20));
        let ev = g.push(&b).unwrap();
        assert!(matches!(ev.last(), Some(Event::Exit(_))));
        assert!(g.ended());
        assert_eq!(g.push(b"anything").unwrap(), vec![], "nothing after the end is read");
        let b = [bytes(&[ready(), GuestFrame::Fail(Fail { code: "setup".into(), message: "no disk".into() })]), b"junk".to_vec()].concat();
        assert!(matches!(all(node_caps(1 << 20), &b).unwrap().last(), Some(Event::Fail(f)) if f.code == "setup"));
    }

    #[test]
    fn parse_a_stream_that_closes_early_is_broken() {
        let mut g = GuestReader::new(node_caps(1 << 20));
        g.push(&bytes(&[ready()])).unwrap();
        assert_eq!(g.closed(), ProtoError::Order("the stream ended before Exit or Fail"));
        let mut g = GuestReader::new(node_caps(1 << 20));
        let b = bytes(&[ready(), exit(0)]);
        g.push(&b[..b.len() - 2]).unwrap();
        assert_eq!(g.closed(), ProtoError::Truncated, "inside a frame");
    }

    /// What the guest says about itself comes out only as its claim: a
    /// hostile exit code or stats value is carried, never trusted.
    #[test]
    fn parse_keeps_exit_and_stats_untrusted() {
        let b = bytes(&[ready(), GuestFrame::Stats(Stats { cpu_ms: Some(u64::MAX), peak_rss_bytes: Some(0), disk_used_bytes: None }), exit(i32::MIN)]);
        let ev = all(node_caps(1 << 20), &b).unwrap();
        let Event::Stats(s) = &ev[1] else { panic!("{ev:?}") };
        assert_eq!(s.guest_claims().cpu_ms, Some(u64::MAX));
        let Event::Exit(x) = &ev[2] else { panic!("{ev:?}") };
        assert_eq!(x.guest_claims().code, Some(i32::MIN));
    }

    /// Random and mutated streams in random splits: never a panic, every
    /// output within the node's cap, nothing after an end event, and the
    /// reader spent after its first error.
    #[test]
    fn parse_survives_hostile_streams() {
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut rnd = move |n: usize| -> usize {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n.max(1) as u64) as usize
        };
        let good = bytes(&[ready(), GuestFrame::Out(STDOUT, vec![b'o'; 300]), GuestFrame::Stats(Stats::default()), GuestFrame::Out(STDERR, vec![b'e'; 200]), exit(0)]);
        let cap = 400u64;
        for round in 0..2000 {
            let mut b = if round % 3 == 0 { (0..rnd(4000)).map(|_| rnd(256) as u8).collect::<Vec<u8>>() } else { good.clone() };
            for _ in 0..rnd(6) {
                if !b.is_empty() {
                    let i = rnd(b.len());
                    b[i] = rnd(256) as u8;
                }
            }
            let mut g = GuestReader::new(node_caps(cap));
            let (mut out, mut ended) = (0u64, false);
            let mut at = 0;
            while at < b.len() {
                let n = 1 + rnd(b.len() - at);
                match g.push(&b[at..at + n]) {
                    Ok(evs) => {
                        for ev in evs {
                            assert!(!ended, "round {round}: nothing after the end");
                            match ev {
                                Event::Out { bytes, .. } => out += bytes.len() as u64,
                                Event::Exit(_) | Event::Fail(_) => ended = true,
                                Event::ArtifactStart { .. } | Event::ArtifactChunk(_) | Event::ArtifactEnd { .. } => panic!("round {round}: an artifact past a zero cap"),
                                _ => {}
                            }
                        }
                    }
                    Err(_) => {
                        assert!(g.push(&bytes(&[exit(0)])).is_err(), "round {round}: spent");
                        break;
                    }
                }
                at += n;
            }
            assert!(out <= cap, "round {round}: {out} output bytes past a {cap} cap");
        }
    }

    // ── section 1: the node's caps ──

    #[test]
    fn node_caps_are_never_wider_than_the_protocol_s() {
        let d = Caps::default();
        for log in [0, 1, 1 << 20, d.out_bytes, d.out_bytes + 1, u64::MAX] {
            let c = node_caps(log);
            assert!(c.out_bytes <= d.out_bytes && c.out_bytes <= log, "{log}");
            assert_eq!((c.artifacts, c.artifact_bytes), (0, 0), "no artifacts in the first cut");
            assert!(c.stats_frames <= d.stats_frames);
        }
    }

    /// The node's own output cap holds even where the worker's (the
    /// protocol default) would allow more: a hijacked worker can't push a
    /// job past its log cap.
    #[test]
    fn node_caps_end_the_session_at_the_job_s_log_cap() {
        let cap = 1000u64;
        let at = bytes(&[ready(), GuestFrame::Out(STDOUT, vec![b'a'; 600]), GuestFrame::Out(STDERR, vec![b'b'; 400]), exit(0)]);
        assert!(matches!(all(node_caps(cap), &at).unwrap().last(), Some(Event::Exit(_))), "exactly at the cap");
        let over = bytes(&[ready(), GuestFrame::Out(STDOUT, vec![b'a'; 600]), GuestFrame::Out(STDERR, vec![b'b'; 401]), exit(0)]);
        assert_eq!(all(node_caps(cap), &over).unwrap_err(), ProtoError::Cap("output"));
        assert!(all(Caps::default(), &over).is_ok(), "the worker's caps would have let it through");
    }

    #[test]
    fn node_caps_allow_no_artifact() {
        let b = bytes(&[ready(), GuestFrame::ArtifactStart(ArtifactStart { name: "out.txt".into(), size: 1 }), GuestFrame::ArtifactChunk(b"x".to_vec()), GuestFrame::ArtifactEnd, exit(0)]);
        assert_eq!(all(node_caps(1 << 20), &b).unwrap_err(), ProtoError::Cap("artifact count"));
    }

    #[test]
    fn node_caps_bound_stats_frames() {
        let mut f = vec![ready()];
        f.extend(std::iter::repeat_n(GuestFrame::Stats(Stats::default()), STATS_FRAMES_MAX as usize + 1));
        f.push(exit(0));
        assert_eq!(all(node_caps(1 << 20), &bytes(&f)).unwrap_err(), ProtoError::Cap("stats frames"));
    }

    // ── section 2: the host side ──

    fn start() -> Start {
        Start { argv: vec!["cargo".into(), "test".into()], env: vec![("CI".into(), "1".into())], cwd: String::new(), timeout_secs: 600, secrets: false }
    }

    fn host_frames(b: &[u8]) -> Vec<HostFrame> {
        let mut d = Decoder::<HostFrame>::new();
        let mut out = Vec::new();
        for c in b.chunks(PUSH_MAX) {
            d.push(c).unwrap();
            while let Some(f) = d.next().unwrap() {
                out.push(f);
            }
        }
        d.finish().unwrap();
        out
    }

    #[test]
    fn the_job_goes_out_as_hello_start_source_run() {
        let src: Vec<u8> = (0..(SOURCE_CHUNK * 2 + 10)).map(|i| i as u8).collect();
        let mut w = Vec::new();
        send_job(&mut w, &start(), &mut &src[..]).unwrap();
        let f = host_frames(&w);
        assert_eq!(f[0], HostFrame::Hello(Hello { proto: PROTO }));
        assert_eq!(f[1], HostFrame::Start(start()));
        let chunks: Vec<&Vec<u8>> = f[2..f.len() - 2].iter().map(|x| match x { HostFrame::SourceChunk(b) => b, other => panic!("{other:?}") }).collect();
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|c| c.len() <= SOURCE_CHUNK));
        assert_eq!(chunks.into_iter().flatten().copied().collect::<Vec<u8>>(), src);
        assert_eq!(f[f.len() - 2..], [HostFrame::SourceEnd, HostFrame::Run]);
    }

    #[test]
    fn a_refused_start_writes_nothing() {
        for (s, code) in [
            (Start { secrets: true, ..start() }, codes::VM_SECRETS_UNSUPPORTED),
            (Start { argv: vec![], ..start() }, codes::VM_START_BAD),
            (Start { cwd: "../up".into(), ..start() }, codes::VM_START_BAD),
            (Start { env: vec![("A=B".into(), "x".into())], ..start() }, codes::VM_START_BAD),
            // Within Start's bounds but too big for one frame: refused
            // before Hello goes out (the Steward, 3a review).
            (Start { argv: vec!["a".repeat(128 * 1024); 10], ..start() }, codes::VM_START_BAD),
        ] {
            let mut w = Vec::new();
            assert_eq!(send_job(&mut w, &s, &mut &b"src"[..]).unwrap_err().0, code, "{s:?}");
            assert!(w.is_empty(), "{s:?}");
        }
    }

    #[test]
    fn cancel_is_one_host_frame() {
        let mut w = Vec::new();
        send_cancel(&mut w).unwrap();
        assert_eq!(host_frames(&w), vec![HostFrame::Cancel]);
    }

    /// A source far bigger than the socket's buffer, to a worker that
    /// never reads.
    fn big_source() -> impl Read {
        std::io::repeat(0).take(64 << 20)
    }

    /// The Steward (3a review): a worker that stops reading can't hold the
    /// node past the job's deadline.
    #[test]
    fn a_worker_that_never_reads_gives_timed_out_on_time() {
        let (node, _worker) = UnixStream::pair().unwrap();
        let t0 = Instant::now();
        let e = send_job_until(&node, Instant::now() + Duration::from_millis(300), &AtomicBool::new(false), &start(), &mut big_source()).unwrap_err();
        assert_eq!(e.0, codes::VM_GUEST_TIMEOUT, "{e:?}");
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
        // The cancel frame too, on the now-full channel.
        let t0 = Instant::now();
        assert_eq!(send_cancel_until(&node, Instant::now() + Duration::from_millis(300)).unwrap_err().0, codes::VM_GUEST_TIMEOUT);
        assert!(t0.elapsed() < Duration::from_secs(3));
    }

    /// The Steward (3a review): a cancel interrupts a blocked send.
    #[test]
    fn a_cancel_interrupts_a_blocked_send() {
        let (node, _worker) = UnixStream::pair().unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c.store(true, Ordering::SeqCst);
        });
        let t0 = Instant::now();
        let e = send_job_until(&node, Instant::now() + Duration::from_secs(30), &cancel, &start(), &mut big_source()).unwrap_err();
        assert_eq!(e.0, codes::VM_CANCELLED, "{e:?}");
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
        t.join().unwrap();
    }

    /// A worker that reads gets the whole job through the bounded writer.
    #[test]
    fn a_reading_worker_gets_the_whole_job() {
        let (node, mut worker) = UnixStream::pair().unwrap();
        let src: Vec<u8> = (0..(SOURCE_CHUNK * 3)).map(|i| (i % 251) as u8).collect();
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            worker.read_to_end(&mut all).unwrap();
            all
        });
        send_job_until(&node, soon(), &AtomicBool::new(false), &start(), &mut &src[..]).unwrap();
        drop(node);
        let f = host_frames(&reader.join().unwrap());
        assert_eq!(f[1], HostFrame::Start(start()));
        assert_eq!(f[f.len() - 1], HostFrame::Run);
    }

    // ── section 3: the read loop over a socket ──

    #[derive(Default)]
    struct Log {
        version: Option<String>,
        out: Vec<(u8, Vec<u8>)>,
        stats: u32,
    }

    impl Sink for Log {
        fn ready(&mut self, v: &str) {
            self.version = Some(v.into());
        }
        fn out(&mut self, s: u8, b: &[u8]) {
            self.out.push((s, b.to_vec()));
        }
        fn stats(&mut self, _s: &Untrusted<Stats>) {
            self.stats += 1;
        }
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    #[test]
    fn the_loop_reads_a_session_to_its_exit() {
        let (mut node, mut worker) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || {
            worker.write_all(&bytes(&[ready(), GuestFrame::Out(STDOUT, b"ok\n".to_vec()), GuestFrame::Stats(Stats::default()), exit(2)])).unwrap();
            worker
        });
        let mut log = Log::default();
        let end = read_guest(&mut node, node_caps(1 << 20), soon(), &AtomicBool::new(false), &mut log);
        let Ok(_w) = t.join() else { panic!() };
        assert!(matches!(&end, End::Exit(x) if x.guest_claims().code == Some(2)), "{end:?}");
        assert_eq!(log.version.as_deref(), Some("0.47.2"));
        assert_eq!(log.out, vec![(STDOUT, b"ok\n".to_vec())]);
        assert_eq!(log.stats, 1);
    }

    #[test]
    fn the_loop_ends_broken_on_a_bad_frame_or_an_early_close() {
        let (mut node, mut worker) = UnixStream::pair().unwrap();
        worker.write_all(&[bytes(&[ready()]), header(FRAME_MAX as u32 + 1, kind_out())].concat()).unwrap();
        assert_eq!(read_guest(&mut node, node_caps(1 << 20), soon(), &AtomicBool::new(false), &mut Log::default()), End::Broken(ProtoError::TooLarge(FRAME_MAX as u64 + 1)));
        let (mut node, mut worker) = UnixStream::pair().unwrap();
        worker.write_all(&bytes(&[ready()])).unwrap();
        drop(worker);
        assert_eq!(read_guest(&mut node, node_caps(1 << 20), soon(), &AtomicBool::new(false), &mut Log::default()), End::Broken(ProtoError::Order("the stream ended before Exit or Fail")));
        let (mut node, mut worker) = UnixStream::pair().unwrap();
        worker.write_all(&bytes(&[ready(), GuestFrame::Out(STDOUT, vec![0; 2000]), exit(0)])).unwrap();
        assert_eq!(read_guest(&mut node, node_caps(1000), soon(), &AtomicBool::new(false), &mut Log::default()), End::Broken(ProtoError::Cap("output")));
    }

    /// The Steward (3a review): empty output frames never reach the sink,
    /// so they can't each cost a stored record.
    #[test]
    fn empty_output_never_reaches_the_sink() {
        let (mut node, mut worker) = UnixStream::pair().unwrap();
        let mut f = vec![ready()];
        f.extend(std::iter::repeat_n(GuestFrame::Out(STDOUT, vec![]), 5000));
        f.push(GuestFrame::Out(STDERR, b"x".to_vec()));
        f.push(exit(0));
        let b = bytes(&f);
        let w = std::thread::spawn(move || worker.write_all(&b).map(|_| worker));
        let mut log = Log::default();
        let end = read_guest(&mut node, node_caps(1000), soon(), &AtomicBool::new(false), &mut log);
        let _ = w.join();
        assert!(matches!(end, End::Exit(_)), "{end:?}");
        assert_eq!(log.out, vec![(STDERR, b"x".to_vec())], "only the non-empty frame");
    }

    #[test]
    fn the_loop_stops_at_its_deadline_or_a_cancel() {
        let (mut node, _worker) = UnixStream::pair().unwrap();
        let t0 = Instant::now();
        assert_eq!(read_guest(&mut node, node_caps(1 << 20), Instant::now() + Duration::from_millis(300), &AtomicBool::new(false), &mut Log::default()), End::TimedOut);
        assert!(t0.elapsed() < Duration::from_secs(5));
        let (mut node, _worker) = UnixStream::pair().unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c.store(true, Ordering::SeqCst);
        });
        assert_eq!(read_guest(&mut node, node_caps(1 << 20), soon(), &cancel, &mut Log::default()), End::Cancelled);
        t.join().unwrap();
    }
}
