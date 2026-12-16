//! The K2-owned IO loop for ptyd sessions (S0 decision A1).
//!
//! In-process sessions keep alacritty's `EventLoop`. A ptyd session's
//! "PTY" is a Unix-socket byte stream from ptyd plus control requests on
//! the owner connection, so this loop is small: read → parse under the
//! Term lock → `Wakeup`; queue input; honour the DEC 2026 sync timeout; on
//! the child's exit send `ChildExit` + `Term::exit` + `Wakeup` exactly as
//! alacritty's loop does (`event_loop.rs:258-271`).
//!
//! Owning the vte `Processor` is the point: when the loop is stopped
//! ([`PtydIo::stop`]) it can `stop_sync` and report the exact replay offset
//! (`Shadow::partial_start`), which alacritty's private `State` makes
//! impossible (`ptyd-s0-results.md` §6).

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::vte::ansi::Processor;
use alacritty_terminal::Term;
use k2_ptyd::client::DataStream;
use k2_ptyd::proto::Request;

use super::client::{Owner, Reconnect, SessionEvent};
use super::shadow::Shadow;
use crate::terminal::osc_status::{OscStatus, OscTap};

/// How long a stream that hit EOF during a ptyd self-upgrade waits for the
/// owner to reconnect (the reader retries for 20 s).
const UPGRADE_WAIT: Duration = Duration::from_secs(25);

pub enum IoMsg {
    Input(Cow<'static, [u8]>),
    /// Stop the loop without touching the child (detach).
    Stop,
}

/// Input bytes one session may have queued in this process: in the
/// channel, in the loop's write queue and not yet taken by the socket.
/// ptyd holds the next bytes (its own budget) and stops reading the stream
/// when the child doesn't read; past both, input is refused here instead
/// of growing the daemon's memory.
pub const INPUT_BUDGET: usize = 2 << 20;
/// What each queued message costs on top of its bytes (so a flood of tiny
/// messages is bounded too).
pub const INPUT_MSG_OVERHEAD: usize = 64;

/// Why input was not queued. Nothing of a refused message is queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputRefused {
    /// The session's input budget is full: its child isn't reading.
    Full,
    /// The IO loop has ended.
    Closed,
}

/// One session's input budget, shared by every producer.
#[derive(Debug)]
pub struct InputBudget {
    used: AtomicUsize,
    limit: usize,
    /// The IO loop has ended: nothing is queued any more, and input is
    /// refused as `Closed`.
    closed: AtomicBool,
}

impl InputBudget {
    fn new(limit: usize) -> InputBudget {
        InputBudget { used: AtomicUsize::new(0), limit, closed: AtomicBool::new(false) }
    }

    /// The loop ended: refuse from now on and hold nothing.
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.used.store(0, Ordering::Release);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Take `n` bytes of credit, all or nothing.
    fn reserve(&self, n: usize) -> bool {
        let mut cur = self.used.load(Ordering::Acquire);
        loop {
            let Some(next) = cur.checked_add(n).filter(|v| *v <= self.limit) else { return false };
            match self.used.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(now) => cur = now,
            }
        }
    }

    /// Give back credit for bytes written to the socket or discarded.
    fn release(&self, n: usize) {
        let mut cur = self.used.load(Ordering::Acquire);
        loop {
            match self.used.compare_exchange_weak(cur, cur.saturating_sub(n), Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(now) => cur = now,
            }
        }
    }

    /// Credit in use (bytes queued plus message overhead); 0 once the loop
    /// ended.
    pub fn used(&self) -> usize {
        if self.is_closed() {
            return 0;
        }
        self.used.load(Ordering::Acquire)
    }
}

/// Cheap, cloneable handle for queueing input (also used by the
/// query-reply sink).
#[derive(Clone)]
pub struct IoSender {
    tx: mpsc::Sender<IoMsg>,
    wake: Arc<OwnedFd>,
    budget: Arc<InputBudget>,
}

impl IoSender {
    /// Queue a message. Input is charged against the session's budget
    /// first and refused whole when it doesn't fit; `Stop` always goes.
    /// Never blocks.
    pub fn send(&self, msg: IoMsg) -> Result<(), InputRefused> {
        let charge = match &msg {
            IoMsg::Input(b) => b.len() + INPUT_MSG_OVERHEAD,
            IoMsg::Stop => 0,
        };
        if charge > 0 && self.budget.is_closed() {
            return Err(InputRefused::Closed);
        }
        if charge > 0 && !self.budget.reserve(charge) {
            // A loop that ended while we checked: say so, not "full".
            return Err(if self.budget.is_closed() { InputRefused::Closed } else { InputRefused::Full });
        }
        if self.tx.send(msg).is_err() {
            self.budget.release(charge);
            return Err(InputRefused::Closed);
        }
        let b = 1u8;
        // SAFETY: one byte to our non-blocking wake pipe; EAGAIN means a
        // wake is already pending, which is fine.
        unsafe { libc::write(self.wake.as_raw_fd(), &b as *const u8 as *const libc::c_void, 1) };
        Ok(())
    }

    /// The session's input budget (diagnostics, tests).
    pub fn budget(&self) -> &InputBudget {
        &self.budget
    }
}

/// What the loop reports when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoEnd {
    /// Total stream bytes read (absolute offset of the next unread byte).
    pub reader_pos: u64,
    /// First byte NOT on the grid after `stop_sync` — the snapshot's
    /// replay offset (S4).
    pub safe_offset: u64,
    /// The child exited (vs. the loop being stopped).
    pub exited: bool,
}

pub struct PtydIo {
    sender: IoSender,
    join: Mutex<Option<JoinHandle<IoEnd>>>,
    reader_pos: Arc<AtomicU64>,
    /// Adoption: the live offset (`attached.end`); 0 for a fresh spawn.
    replay_until: u64,
}

impl PtydIo {
    /// The reader passed the adoption replay (or there was none, or the
    /// loop already ended).
    pub fn replayed(&self) -> bool {
        if self.reader_pos() >= self.replay_until {
            return true;
        }
        match self.join.lock() {
            Ok(g) => g.as_ref().is_none_or(|h| h.is_finished()),
            Err(p) => p.into_inner().as_ref().is_none_or(|h| h.is_finished()),
        }
    }

    pub fn sender(&self) -> IoSender {
        self.sender.clone()
    }

    /// Queue input for the child: `Err(Full)` when its budget is full
    /// (nothing of `bytes` is queued then), `Err(Closed)` after the loop.
    pub fn write(&self, bytes: Cow<'static, [u8]>) -> Result<(), InputRefused> {
        self.sender.send(IoMsg::Input(bytes))
    }

    /// Input credit in use (bytes queued in this process plus overhead).
    pub fn queued_input(&self) -> usize {
        self.sender.budget.used()
    }

    /// Bytes read so far (diagnostics/tests).
    pub fn reader_pos(&self) -> u64 {
        self.reader_pos.load(Ordering::Acquire)
    }

    /// Stop the loop (if still running) and join it. Idempotent; returns
    /// the loop's end report the first time.
    pub fn stop(&self) -> Option<IoEnd> {
        let _ = self.sender.send(IoMsg::Stop);
        let h = match self.join.lock() {
            Ok(mut g) => g.take(),
            Err(p) => p.into_inner().take(),
        }?;
        if h.thread().id() == std::thread::current().id() {
            return None; // never join ourselves
        }
        h.join().ok()
    }
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut p = [0 as RawFd; 2];
    // SAFETY: pipe fills two fds.
    if unsafe { libc::pipe(p.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in p {
        // SAFETY: fcntl on our fresh fds.
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            let fl = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
    }
    // SAFETY: both fresh and owned here.
    Ok(unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) })
}

/// Adoption replay (PRD §7.7, P75): every stream byte below `until` was
/// already answered by the previous daemon, so it goes through the Term
/// with query replies muted. `on_live` runs exactly once, when the reader
/// reaches `until` (before the first live byte is parsed); it unmutes.
pub struct Replay {
    pub until: u64,
    pub on_live: Box<dyn FnOnce() + Send>,
    /// Runs exactly once, at or after `on_live`, as soon as no byte from
    /// below `until` can still take effect: no escape sequence that began in
    /// the replay is unfinished, and no synchronized update (DEC 2026) that
    /// began there is still buffered. Until then an event can still come
    /// from bytes the previous daemon already handled (an OSC 52 copy whose
    /// terminator is the first live byte, say): the session mutes OSC 52
    /// copies and bells until this runs.
    pub on_history_done: Box<dyn FnOnce() + Send>,
}

/// Start the loop for one session. `install_sink` receives the input
/// sender BEFORE the thread starts, so the terminal-query reply sink exists
/// before the first byte is parsed (same guarantee as the in-process path).
/// `osc`: the session's OSC 7501 state (live from the first byte).
#[allow(clippy::too_many_arguments)]
pub fn start<L>(
    sid: String,
    stream: DataStream,
    term: Arc<FairMutex<Term<L>>>,
    listener: L,
    owner: Arc<Owner>,
    events: mpsc::Receiver<SessionEvent>,
    install_sink: impl FnOnce(IoSender),
    osc: Arc<OscStatus>,
) -> io::Result<PtydIo>
where
    L: EventListener + Send + 'static,
{
    start_with_replay(sid, stream, term, listener, owner, events, install_sink, None, osc)
}

/// [`start`] for an adopted session: bytes below `replay.until` are a
/// muted replay (P75), and never count as OSC 7501 reports.
#[allow(clippy::too_many_arguments)]
pub fn start_with_replay<L>(
    sid: String,
    stream: DataStream,
    term: Arc<FairMutex<Term<L>>>,
    listener: L,
    owner: Arc<Owner>,
    events: mpsc::Receiver<SessionEvent>,
    install_sink: impl FnOnce(IoSender),
    replay: Option<Replay>,
    osc: Arc<OscStatus>,
) -> io::Result<PtydIo>
where
    L: EventListener + Send + 'static,
{
    let (wake_r, wake_w) = pipe()?;
    let (tx, rx) = mpsc::channel();
    let budget = Arc::new(InputBudget::new(INPUT_BUDGET));
    let sender = IoSender { tx, wake: Arc::new(wake_w), budget: Arc::clone(&budget) };
    install_sink(sender.clone());
    let reader_pos = Arc::new(AtomicU64::new(stream.start));
    let pos = Arc::clone(&reader_pos);
    let replay_until = replay.as_ref().map(|r| r.until).unwrap_or(0);
    let gen = owner.generation();
    let join = std::thread::Builder::new().name(format!("ptyd-io {sid}")).spawn(move || {
        let mut l = Loop {
            sid,
            term,
            listener,
            gen,
            owner,
            events,
            rx,
            wake_r,
            parser: Processor::new(),
            shadow: Shadow::at(stream.start),
            wq: VecDeque::new(),
            budget,
            pos,
            replay,
            // OSC 7501: nothing below the adoption's live offset counts
            // (a fresh spawn is live from its first byte).
            osc: OscTap::new(osc, replay_until),
            history: None,
            ckpt_at: Instant::now(),
            ckpt_pos: stream.start,
            ckpt_writer: None,
        };
        l.run(stream)
    })?;
    Ok(PtydIo { sender, join: Mutex::new(Some(join)), reader_pos, replay_until })
}

/// However the loop ends (exit, stop, detach, a panic), the session's
/// input budget closes: what was queued is dropped with the loop, and
/// writers are told `Closed` instead of `Full` from then on.
impl<L: EventListener> Drop for Loop<L> {
    fn drop(&mut self) {
        self.budget.close();
        self.wq.clear();
        while self.rx.try_recv().is_ok() {}
    }
}

struct Loop<L: EventListener> {
    sid: String,
    term: Arc<FairMutex<Term<L>>>,
    listener: L,
    owner: Arc<Owner>,
    /// The owner generation this stream was attached under (S7: a newer one
    /// means ptyd upgraded in place and the stream must be reattached).
    gen: u64,
    events: mpsc::Receiver<SessionEvent>,
    rx: mpsc::Receiver<IoMsg>,
    wake_r: OwnedFd,
    parser: Processor,
    shadow: Shadow,
    wq: VecDeque<u8>,
    /// Shared with every [`IoSender`]: `wq` and the channel together stay
    /// within [`INPUT_BUDGET`].
    budget: Arc<InputBudget>,
    pos: Arc<AtomicU64>,
    replay: Option<Replay>,
    /// OSC 7501 program status, read beside the parser (passive).
    osc: OscTap,
    /// After the replay's live offset (the `until`), its
    /// [`Replay::on_history_done`], waiting for the last sequence or
    /// synchronized update begun below that offset to finish.
    history: Option<(u64, Box<dyn FnOnce() + Send>)>,
    /// S4: the last screen checkpoint (time, stream offset).
    ckpt_at: Instant,
    ckpt_pos: u64,
    /// The checkpoint writer in flight (security review F2: joined before
    /// the session's exit cleanup removes the file, so a write can never
    /// land after it).
    ckpt_writer: Option<JoinHandle<()>>,
}

/// S4: while output keeps changing, save the screen this often, so a
/// daemon crash (no detach) still restores it.
pub const CHECKPOINT_EVERY: Duration = Duration::from_secs(30);

/// [`CHECKPOINT_EVERY`], or (debug builds only, tests) `K2_PTYD_TEST_CKPT_MS`.
fn checkpoint_every() -> Duration {
    if cfg!(debug_assertions) {
        if let Some(ms) = std::env::var("K2_PTYD_TEST_CKPT_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            return Duration::from_millis(ms);
        }
    }
    CHECKPOINT_EVERY
}

/// Debug builds only (tests): stretch the checkpoint writer, to widen the
/// window in which a session can end while a write is in flight.
fn test_writer_delay() -> Option<Duration> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("K2_PTYD_TEST_CKPT_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()).map(Duration::from_millis)
}

/// How many times [`attach_retrying`] tries before giving up.
pub(crate) const ATTACH_TRIES: u32 = 20;
/// After a failed try, the next attach starts this far behind the live end.
const ATTACH_TAIL: u64 = 256 << 10;

/// Why [`attach_retrying`] gave up.
#[derive(Debug)]
pub(crate) enum AttachGaveUp {
    /// The session ended meanwhile (its exit event), or ptyd is gone or no
    /// longer has the session (`OwnerLost`).
    Ended(SessionEvent),
    /// The session still runs, but no attach held for [`ATTACH_TRIES`] tries.
    Exhausted,
}

/// Attach a data stream for `sid`, retrying while the program writes
/// faster than an attach can complete. ptyd answers an attach by queueing
/// its `attached` reply; if more output overruns the ring before that reply
/// is written, ptyd drops the reply and closes the connection (an `Overrun`
/// event follows on the owner connection). So after a failed try the next
/// attach starts near the live end (the bytes before it were lost anyway),
/// with a growing pause between tries.
///
/// The first try starts at `floor`; later ones never before it. Used by a
/// fresh spawn's first attach (`floor` 0) and by the IO loop's reattach
/// after an overrun (`floor` = the next unread byte). Overrun events seen
/// meanwhile are consumed; any other event ends the attempt.
pub(crate) fn attach_retrying(owner: &Owner, sid: &str, events: &mpsc::Receiver<SessionEvent>, floor: u64) -> Result<DataStream, AttachGaveUp> {
    for attempt in 0..ATTACH_TRIES {
        let from = if attempt == 0 {
            floor
        } else {
            match owner.request(Request::List) {
                Ok(k2_ptyd::proto::Reply::Sessions { sessions }) => match sessions.iter().find(|s| s.sid == sid) {
                    Some(info) if matches!(info.state, k2_ptyd::proto::SessionState::Running) => info.ring_end.saturating_sub(ATTACH_TAIL).max(floor),
                    // Exited: its exit event is on the way (skip overruns
                    // left over from the failed tries).
                    Some(_) => return Err(AttachGaveUp::Ended(next_non_overrun(events, Duration::from_secs(2)))),
                    None => return Err(AttachGaveUp::Ended(SessionEvent::OwnerLost)),
                },
                _ => return Err(AttachGaveUp::Ended(SessionEvent::OwnerLost)),
            }
        };
        match owner.attach(sid, from) {
            Ok(s) => return Ok(s),
            Err(e) => crate::log_debug!("[ptyd] session={} attach at {} failed (try {}): {}", sid, from, attempt + 1, e),
        }
        // An exit that arrived meanwhile ends the attempt; a further
        // overrun just means "try again".
        while let Ok(ev) = events.try_recv() {
            if !matches!(ev, SessionEvent::Overrun { .. }) {
                return Err(AttachGaveUp::Ended(ev));
            }
        }
        std::thread::sleep(Duration::from_millis(10 * u64::from(attempt + 1)));
    }
    Err(AttachGaveUp::Exhausted)
}

/// The next event that isn't an overrun, or `OwnerLost` after `within`.
fn next_non_overrun(events: &mpsc::Receiver<SessionEvent>, within: Duration) -> SessionEvent {
    let deadline = Instant::now() + within;
    loop {
        match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(SessionEvent::Overrun { .. }) => continue,
            Ok(ev) => return ev,
            Err(_) => return SessionEvent::OwnerLost,
        }
    }
}

enum Step {
    Continue,
    Stopped,
    Eof,
}

/// Can a byte from below `until` still take effect? Yes while an escape /
/// UTF-8 sequence that began there is unfinished, or while the parser
/// buffers a synchronized update that began there (`sync_active`: the
/// parser's own state, so a sync the timeout already flushed counts as done).
fn history_pending(shadow: &Shadow, sync_active: bool, until: u64) -> bool {
    shadow.partial_start() < until || (sync_active && shadow.sync_start().is_some_and(|s| s < until))
}

const READ_CHUNK: usize = 64 * 1024;
const MAX_READ_PER_WAKE: usize = 1 << 20;

impl<L: EventListener> Loop<L> {
    fn run(&mut self, stream: DataStream) -> IoEnd {
        let (pending, mut sock) = stream.into_parts();
        if sock.set_nonblocking(true).is_err() {
            return self.finish_exit(SessionEvent::OwnerLost);
        }
        // Nothing to replay (empty backlog): live from the first byte.
        if self.replay.as_ref().is_some_and(|r| r.until <= self.shadow.pos()) {
            self.go_live();
        }
        if !pending.is_empty() {
            self.process(&pending);
        }
        loop {
            match self.turn(&mut sock) {
                Step::Continue => {}
                Step::Stopped => return self.finish_stop(),
                Step::Eof => {
                    // §7.10 (S7): ptyd is exec'ing a new image. The agent
                    // keeps running; once the owner reconnected (same boot
                    // id), reattach at the exact next unread byte — no
                    // loss, no duplicate. Anything else falls through.
                    if self.owner.upgrade_in_flight(self.gen) {
                        match self.owner.wait_reconnected(self.gen, UPGRADE_WAIT) {
                            Reconnect::Changed(g) => {
                                self.gen = g;
                                if self.reattach(&mut sock) {
                                    continue;
                                }
                            }
                            Reconnect::Unchanged => {}
                            Reconnect::Dead => return self.finish_exit(SessionEvent::OwnerLost),
                        }
                    }
                    // Stream EOF: the child exited (ptyd drains, then closes),
                    // an overrun closed it, or ptyd is gone. Ask the event
                    // channel which.
                    match self.events.recv_timeout(Duration::from_secs(2)) {
                        Ok(SessionEvent::Overrun { lost_bytes }) => {
                            crate::log_debug!("[ptyd] session={} overrun lost={} — reattaching", self.sid, lost_bytes);
                            if let Err(ev) = self.reattach_after_overrun(&mut sock) {
                                return self.finish_exit(ev);
                            }
                        }
                        Ok(ev) => return self.finish_exit(ev),
                        Err(_) => return self.finish_exit(SessionEvent::OwnerLost),
                    }
                }
            }
        }
    }

    /// After an overrun: reattach with [`attach_retrying`] (the agent may
    /// keep writing faster than this loop drains) and swap the new stream
    /// in. `Err(event)` ends the session: the child exited meanwhile, ptyd
    /// is gone / the session no longer exists, or no attach held.
    fn reattach_after_overrun(&mut self, sock: &mut UnixStream) -> Result<(), SessionEvent> {
        match attach_retrying(&self.owner, &self.sid, &self.events, self.shadow.pos()) {
            Ok(s) => {
                if self.adopt_stream(sock, s) {
                    Ok(())
                } else {
                    Err(SessionEvent::OwnerLost)
                }
            }
            Err(AttachGaveUp::Ended(ev)) => Err(ev),
            Err(AttachGaveUp::Exhausted) => {
                crate::log_debug!("[ptyd] session={}: no stable reattach after {ATTACH_TRIES} tries", self.sid);
                Err(SessionEvent::OwnerLost)
            }
        }
    }

    /// Attach a new stream at the next unread offset and swap it in.
    /// `false` when ptyd refused (the session is gone). If the ring has
    /// already moved past that offset (an overrun), bytes were lost and the
    /// scanner restarts at the new start.
    fn reattach(&mut self, sock: &mut UnixStream) -> bool {
        let from = self.shadow.pos();
        match self.owner.attach(&self.sid, from) {
            Ok(s) => self.adopt_stream(sock, s),
            Err(e) => {
                crate::log_debug!("[ptyd] session={} reattach at {} failed: {}", self.sid, from, e);
                false
            }
        }
    }

    /// Swap in a freshly attached stream. When it doesn't start at the
    /// next unread offset (an overrun, or a retry that attached near the
    /// live end), the bytes between were lost and the scanner restarts at
    /// the stream's start.
    ///
    /// OSC 7501 (every reattach: post-exec and overrun): the new stream's
    /// bytes below its `end` were written while nobody read them, so they
    /// are fenced before any of them (the pre-read bytes included) is
    /// scanned; a lost stretch also clears every record.
    fn adopt_stream(&mut self, sock: &mut UnixStream, s: DataStream) -> bool {
        let want = self.shadow.pos();
        self.osc.reattach(s.start != want, s.end);
        if s.start != want {
            crate::log_debug!("[ptyd] session={} reattached at {} (wanted {}): {} byte(s) lost", self.sid, s.start, want, s.start.saturating_sub(want));
            self.shadow = Shadow::at(s.start);
            self.pos.store(s.start, Ordering::Release);
        }
        let (p, ns) = s.into_parts();
        if ns.set_nonblocking(true).is_err() {
            return false;
        }
        *sock = ns;
        if !p.is_empty() {
            self.process(&p);
        }
        true
    }

    fn turn(&mut self, sock: &mut UnixStream) -> Step {
        self.maybe_checkpoint();
        let sync_deadline = self.parser.sync_timeout().sync_timeout();
        let mut timeout_ms: i32 = match sync_deadline {
            Some(d) => d.saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128) as i32,
            None => -1,
        };
        // Wake for a due checkpoint when output changed since the last one.
        if self.shadow.pos() != self.ckpt_pos {
            let due = (self.ckpt_at + checkpoint_every()).saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128) as i32;
            timeout_ms = if timeout_ms < 0 { due } else { timeout_ms.min(due) };
        }
        let mut fds = [
            libc::pollfd { fd: sock.as_raw_fd(), events: libc::POLLIN | if self.wq.is_empty() { 0 } else { libc::POLLOUT }, revents: 0 },
            libc::pollfd { fd: self.wake_r.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: two valid pollfds.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms) };
        if n < 0 {
            return if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted { Step::Continue } else { Step::Eof };
        }
        if n == 0 {
            // Synchronized-update timeout (same as alacritty's loop).
            if self.parser.sync_timeout().sync_timeout().is_some() {
                let mut t = self.term.lock();
                self.parser.stop_sync(&mut *t);
                drop(t);
                self.maybe_history_done();
                self.listener.send_event(Event::Wakeup);
            }
            return Step::Continue;
        }
        if fds[1].revents != 0 {
            let mut b = [0u8; 64];
            // SAFETY: draining our non-blocking pipe.
            while unsafe { libc::read(self.wake_r.as_raw_fd(), b.as_mut_ptr() as *mut libc::c_void, b.len()) } > 0 {}
            while let Ok(m) = self.rx.try_recv() {
                match m {
                    IoMsg::Input(bytes) => {
                        // The bytes stay charged until written or discarded.
                        self.budget.release(INPUT_MSG_OVERHEAD);
                        self.wq.extend(bytes.iter());
                    }
                    IoMsg::Stop => return Step::Stopped,
                }
            }
        }
        let re = fds[0].revents;
        if re & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            let mut buf = [0u8; READ_CHUNK];
            let mut total = 0usize;
            loop {
                match sock.read(&mut buf) {
                    Ok(0) => {
                        if total > 0 {
                            self.wakeup_after(total);
                        }
                        return Step::Eof;
                    }
                    Ok(n) => {
                        self.feed(&buf[..n]);
                        total += n;
                        if total >= MAX_READ_PER_WAKE {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        if total > 0 {
                            self.wakeup_after(total);
                        }
                        return Step::Eof;
                    }
                }
            }
            if total > 0 {
                self.wakeup_after(total);
            }
        }
        if !self.wq.is_empty() {
            loop {
                let (a, _) = self.wq.as_slices();
                if a.is_empty() {
                    break;
                }
                match sock.write(a) {
                    Ok(n) => {
                        self.wq.drain(..n);
                        self.budget.release(n);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        // S7: input typed while ptyd upgrades goes to the
                        // reattached stream.
                        if !self.owner.upgrade_in_flight(self.gen) {
                            self.budget.release(self.wq.len());
                            self.wq.clear();
                        }
                        break;
                    }
                }
            }
        }
        Step::Continue
    }

    fn feed(&mut self, bytes: &[u8]) {
        if let Some(until) = self.replay.as_ref().map(|r| r.until) {
            let pos = self.shadow.pos();
            if pos.saturating_add(bytes.len() as u64) >= until {
                // The replay ends inside (or exactly at the end of) this
                // chunk: muted part, unmute, live part (P75: muting ends
                // exactly at the live offset).
                let cut = (until.saturating_sub(pos) as usize).min(bytes.len());
                self.feed_raw(&bytes[..cut], false);
                self.go_live();
                if cut < bytes.len() {
                    self.feed_raw(&bytes[cut..], true);
                }
                return;
            }
        }
        let is_live = self.replay.is_none();
        self.feed_raw(bytes, is_live);
    }

    /// `is_live`: not the adoption replay (OSC 7501 also checks its own
    /// fence, readiness and closing).
    fn feed_raw(&mut self, bytes: &[u8], is_live: bool) {
        if bytes.is_empty() {
            return;
        }
        // OSC 7501 first: liveness and readiness are sampled as the bytes
        // arrive, not after waiting on the Term lock.
        self.osc.feed(self.shadow.pos(), bytes, !is_live);
        {
            let mut t = self.term.lock();
            self.parser.advance(&mut *t, bytes);
        }
        self.shadow.feed(bytes);
        self.pos.store(self.shadow.pos(), Ordering::Release);
        self.maybe_history_done();
    }

    /// S4 checkpoint: every [`CHECKPOINT_EVERY`] while output changed, and
    /// only outside a synchronized update (then every byte before
    /// `partial_start` is on the grid and none after, exactly as at
    /// detach). Never during the adoption replay. The grid is cloned under
    /// the Term lock; encoding and the file write run on another thread.
    fn maybe_checkpoint(&mut self) {
        if self.replay.is_some()
            || self.shadow.pos() == self.ckpt_pos
            || self.ckpt_at.elapsed() < checkpoint_every()
            || self.parser.sync_timeout().sync_timeout().is_some()
            // One writer at a time: never a newer save racing an older one.
            || self.ckpt_writer.as_ref().is_some_and(|h| !h.is_finished())
        {
            return;
        }
        let offset = self.shadow.partial_start();
        let snap = super::snapshot::Snapshot::capture(&*self.term.lock(), offset);
        self.ckpt_at = Instant::now();
        self.ckpt_pos = self.shadow.pos();
        let sid = self.sid.clone();
        let delay = test_writer_delay();
        self.ckpt_writer = std::thread::Builder::new()
            .name("ptyd-ckpt".into())
            .spawn(move || {
                if let Some(d) = delay {
                    std::thread::sleep(d);
                }
                if let Err(e) = super::snapshot::write(&sid, &snap) {
                    crate::log_debug!("[ptyd] session={sid}: screen checkpoint not saved: {e}");
                }
            })
            .ok();
    }

    /// Wait for the checkpoint writer in flight, if any (F2).
    fn join_checkpoint(&mut self) {
        if let Some(h) = self.ckpt_writer.take() {
            let _ = h.join();
        }
    }

    fn go_live(&mut self) {
        if let Some(r) = self.replay.take() {
            (r.on_live)();
            self.history = Some((r.until, r.on_history_done));
            self.maybe_history_done();
        }
    }

    /// Run the replay's [`Replay::on_history_done`] once nothing begun below
    /// its live offset is still pending in the parser.
    fn maybe_history_done(&mut self) {
        let Some(until) = self.history.as_ref().map(|(u, _)| *u) else {
            return;
        };
        if history_pending(&self.shadow, self.parser.sync_timeout().sync_timeout().is_some(), until) {
            return;
        }
        if let Some((_, done)) = self.history.take() {
            done();
        }
    }

    fn process(&mut self, bytes: &[u8]) {
        self.feed(bytes);
        self.wakeup_after(bytes.len());
    }

    /// alacritty: "queue terminal redraw unless all processed bytes were
    /// synchronized".
    fn wakeup_after(&self, processed: usize) {
        if self.parser.sync_bytes_count() < processed {
            self.listener.send_event(Event::Wakeup);
        }
    }

    fn finish_stop(&mut self) -> IoEnd {
        // detach() saves the screen next; an older checkpoint must not land
        // after it.
        self.join_checkpoint();
        // OSC 7501: closed before `go_live`, so stopping never opens intake.
        self.osc.close();
        self.go_live();
        let mut t = self.term.lock();
        self.parser.stop_sync(&mut *t);
        drop(t);
        IoEnd { reader_pos: self.shadow.pos(), safe_offset: self.shadow.partial_start(), exited: false }
    }

    fn finish_exit(&mut self, ev: SessionEvent) -> IoEnd {
        use std::os::unix::process::ExitStatusExt;
        // OSC 7501: the exit wins over any late report (closed before
        // `go_live` and before `ChildExit` goes out).
        self.osc.close();
        self.go_live();
        // ptyd gone: its terminals were freed with it, before any scope was
        // emptied (MUST 3: emptied before the next new terminal).
        if matches!(ev, SessionEvent::OwnerLost) {
            crate::agent_pty_hold::ptyd_lost(&self.sid);
        }
        let status = match ev {
            SessionEvent::Exited { code: Some(c), .. } => Some(std::process::ExitStatus::from_raw((c & 0xff) << 8)),
            SessionEvent::Exited { signal: Some(s), .. } => Some(std::process::ExitStatus::from_raw(s & 0x7f)),
            // ptyd vanished: its agents got SIGHUP from the master closing.
            SessionEvent::OwnerLost => Some(std::process::ExitStatus::from_raw(libc::SIGHUP)),
            _ => None,
        };
        {
            let mut t = self.term.lock();
            self.parser.stop_sync(&mut *t);
        }
        if let Some(st) = status {
            self.listener.send_event(Event::ChildExit(st));
        }
        self.term.lock().exit();
        self.listener.send_event(Event::Wakeup);
        // The exit is consumed: drop ptyd's record (P25/P32; a held
        // terminal's waits for its scope to be empty) and the cell listener
        // ptyd held for it (P44; an unknown name is fine).
        super::finished(&self.owner, &self.sid, None);
        self.owner.release_fd(&super::cell_listener_name(&self.sid));
        self.owner.unwatch(&self.sid);
        super::adopt::release_conversations_of(&self.sid);
        // S-5: the session ended; its saved screen goes — after any
        // checkpoint write in flight, so none can re-create it (F2).
        self.join_checkpoint();
        super::snapshot::remove(&self.sid);
        IoEnd { reader_pos: self.shadow.pos(), safe_offset: self.shadow.partial_start(), exited: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanned(bytes: &[u8]) -> Shadow {
        let mut s = Shadow::at(0);
        s.feed(bytes);
        s
    }

    /// The live offset is 10 in each case: what can still come from the
    /// replayed bytes below it.
    #[test]
    fn history_is_pending_while_a_replayed_sequence_or_sync_is_open() {
        // A copy whose OSC began in the replay and hasn't ended.
        let open = scanned(b"abc\x1b]52;c;aGk=");
        assert!(history_pending(&open, false, 10));
        // Its terminator arrived live: nothing from before is pending.
        let closed = scanned(b"abc\x1b]52;c;aGk=\x07zz");
        assert!(!history_pending(&closed, false, 10));
        // A synchronized update begun in the replay, still buffered.
        let sync = scanned(b"\x1b[?2026habcdefgh");
        assert!(history_pending(&sync, true, 10));
        // The same update flushed by the timeout: done.
        assert!(!history_pending(&sync, false, 10));
        // An update begun after the live offset is not history.
        let late = scanned(b"0123456789ab\x1b[?2026hxy");
        assert!(!history_pending(&late, true, 10));
    }
}
