//! OSC 7501 (the Program Status Protocol, rev 0.4) read from a session's
//! PTY output as a passive, unverified display hint
//! (`prd-osc7501-status-v3.md` §2.1, §3.1, §4.2).
//!
//! A program may report its own state on its terminal:
//! `ESC ] 7501 ; state=working:progress=40 BEL`. K2 reads those reports
//! from the raw byte stream, beside the terminal parser, and keeps the
//! protocol's records per session. The folded result ([`OscHint`]) is a
//! hint the UI may show for a session whose verified status (hooks,
//! transcripts) has nothing to say. It is never evidence: the daemon's
//! activity store keeps it apart from the row it schedules on.
//!
//! What this module guarantees:
//! - **Passive.** A query (`OSC 7501 ; ?`) is parsed and ignored. Nothing
//!   is ever written back to the program.
//! - **Live reports only.** Reports are accepted only from bytes the
//!   program wrote while this daemon was reading live: never from an
//!   adoption replay, never from a reattach backlog, never before an
//!   adopted session's activity row is restored, never after stop/exit.
//!   Liveness is decided at a frame's first byte (`ESC`), so a frame that
//!   starts before the live point and ends after it is still dropped.
//! - **No free text kept.** `app`, `title` and `msg` are checked (limits,
//!   base64, UTF-8, control characters) and dropped. Ids are kept only as
//!   keyed hashes. Nothing from a report is logged.
//! - **Bounded.** A frame is at most 4,096 bytes from `ESC ]` through its
//!   terminator; at most 256 records per session, least recently updated
//!   evicted first.
//!
//! The pieces: [`parse_report`] (one report, validated whole before any
//! use), [`Osc7501Table`] (the records), [`Scanner`] (frames from a byte
//! stream), [`OscStatus`] (one session's shared state and its
//! latest-value channel) and [`OscTap`] (one IO loop's view: the scanner
//! plus the live fence).

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::GeneralPurposeConfig;
use base64::engine::{DecodePaddingMode, GeneralPurpose};
use base64::Engine;
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::watch;

/// Whole frame, `ESC ]` through the terminator (protocol limit).
pub const MAX_SEQUENCE: usize = 4096;
/// Records per session (protocol limit; it requires at least 64).
pub const MAX_RECORDS: usize = 256;
const MAX_KEY: usize = 16;
const MAX_APP: usize = 32;
const MAX_TITLE_ENCODED: usize = 256;
const MAX_TITLE_DECODED: usize = 192;
const MAX_MSG_ENCODED: usize = 2732;
const MAX_MSG_DECODED: usize = 2048;
const MAX_ID: usize = 128;
const MAX_SEGMENT: usize = 32;
const MAX_DEPTH: usize = 8;

/// A `working` or `blocked` record stops showing this long after its last
/// report (presentation only: the record stays until replaced or cleared).
pub const BUSY_SHOW_FOR: Duration = Duration::from_secs(10 * 60);
/// A `done` or `error` record stops showing this long after its report.
pub const FINISHED_SHOW_FOR: Duration = Duration::from_secs(5 * 60);

/// Standard base64, padding optional, trailing bits must be zero.
const B64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

// ── The hint (what leaves this module) ─────────────────────────────────

/// What the folded records say, in the UI's words. `Waiting` is the
/// protocol's `blocked`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OscHintState {
    Working,
    Waiting,
    Done,
    Error,
}

/// What a `blocked` record waits for (protocol `kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OscBlockedKind {
    Permission,
    Question,
    Auth,
}

/// The unverified hint for one session: a program said this about itself
/// on its terminal. Display only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OscHint {
    pub state: OscHintState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<OscBlockedKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
}

impl OscHint {
    /// `{ state, kind?, progress? }` (the row's `oscHint`).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

// ── One report ─────────────────────────────────────────────────────────

/// The protocol's `state` values (`clear` is an action, not a state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    Clear,
}

/// A validated report. `id` borrows the frame and is hashed, never kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report<'a> {
    /// `None` = the root record (the `id` key was absent).
    pub id: Option<&'a [u8]>,
    pub state: ReportState,
    pub kind: Option<OscBlockedKind>,
    pub progress: Option<u8>,
}

/// Why a report was ignored (nothing from it is applied).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// A size limit was broken (key, `app`, `title`, `msg`, `id`).
    Limit,
    /// No `state`, or one this protocol revision doesn't know.
    NoState,
    /// `id` is present but empty or outside the id grammar.
    BadId,
    /// `title` or `msg` is not base64 of single-line UTF-8 text.
    BadText,
}

fn trim(b: &[u8]) -> &[u8] {
    let start = b.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(b.len());
    let end = b.iter().rposition(|c| !c.is_ascii_whitespace()).map_or(start, |i| i + 1);
    &b[start..end]
}

/// The protocol's value bytes: `[A-Za-z0-9_.,+/=-]`.
fn is_value_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b',' | b'+' | b'/' | b'=' | b'-')
}

/// An id segment's bytes: `[A-Za-z0-9_.+-]`.
fn is_segment_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')
}

/// The id size limits (checked on every `id` in the report).
fn id_within_limits(v: &[u8]) -> bool {
    v.len() <= MAX_ID && v.split(|b| *b == b'/').count() <= MAX_DEPTH && v.split(|b| *b == b'/').all(|s| s.len() <= MAX_SEGMENT)
}

/// The id grammar: 1–8 `/`-separated segments of 1–32 segment bytes.
fn id_is_valid(v: &[u8]) -> bool {
    !v.is_empty() && id_within_limits(v) && v.split(|b| *b == b'/').all(|s| !s.is_empty() && s.iter().all(|b| is_segment_byte(*b)))
}

/// A Unicode C0 or C1 control (or DEL), checked on decoded characters:
/// a valid multi-byte character can hold bytes in 0x80–0x9F.
fn is_control_scalar(c: char) -> bool {
    matches!(c, '\u{0000}'..='\u{001F}' | '\u{007F}'..='\u{009F}')
}

/// `title` / `msg`: encoded size, base64, decoded size, UTF-8, no control
/// characters. The decoded text is dropped on return.
fn check_text(v: &[u8], max_encoded: usize, max_decoded: usize) -> Result<(), Rejected> {
    if v.len() > max_encoded {
        return Err(Rejected::Limit);
    }
    let decoded = B64.decode(v).map_err(|_| Rejected::BadText)?;
    if decoded.len() > max_decoded {
        return Err(Rejected::Limit);
    }
    let text = std::str::from_utf8(&decoded).map_err(|_| Rejected::BadText)?;
    if text.chars().any(is_control_scalar) {
        return Err(Rejected::BadText);
    }
    Ok(())
}

/// `progress`: an integer 0..=100, else absent.
fn parse_progress(v: &[u8]) -> Option<u8> {
    if v.is_empty() || v.len() > 3 || !v.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = v.iter().fold(0u16, |n, d| n * 10 + u16::from(d - b'0'));
    (n <= 100).then_some(n as u8)
}

/// Parse and validate one report (the payload after `7501;`). The whole
/// report is checked before anything is used: pairs split on `:`, each
/// key and value trimmed, malformed pairs skipped (no `=`, a key outside
/// `[a-z]+`, a value byte outside the value set), unknown keys ignored,
/// the last of a repeated key wins. A broken size limit, bad base64,
/// invalid UTF-8 or a control character rejects the report.
pub fn parse_report(payload: &[u8]) -> Result<Report<'_>, Rejected> {
    let mut state: Option<&[u8]> = None;
    let mut id: Option<&[u8]> = None;
    let mut kind: Option<&[u8]> = None;
    let mut progress: Option<&[u8]> = None;
    for pair in payload.split(|b| *b == b':') {
        let Some(eq) = pair.iter().position(|b| *b == b'=') else { continue };
        let key = trim(&pair[..eq]);
        let value = trim(&pair[eq + 1..]);
        if key.len() > MAX_KEY {
            return Err(Rejected::Limit);
        }
        if key.is_empty() || !key.iter().all(u8::is_ascii_lowercase) {
            continue;
        }
        let clean = value.iter().all(|b| is_value_byte(*b));
        // Known keys are dispatched before a bad value byte can drop the
        // pair: a present `id` with a bad byte must refuse the report (it
        // never falls back to the root), and `app`, `title` and `msg` with a
        // bad byte refuse it too. `state`, `kind`, `progress` and unknown
        // keys with a bad byte are malformed pairs, skipped.
        match key {
            b"id" => {
                if !id_within_limits(value) {
                    return Err(Rejected::Limit);
                }
                id = Some(value);
            }
            // `app`, `title` and `msg` are never kept: they are checked
            // only so a report breaking a limit or the value set is refused
            // whole.
            b"app" => {
                if value.len() > MAX_APP {
                    return Err(Rejected::Limit);
                }
                if !clean {
                    return Err(Rejected::BadText);
                }
            }
            b"title" | b"msg" if !clean => return Err(Rejected::BadText),
            b"title" => check_text(value, MAX_TITLE_ENCODED, MAX_TITLE_DECODED)?,
            b"msg" => check_text(value, MAX_MSG_ENCODED, MAX_MSG_DECODED)?,
            _ if !clean => continue,
            b"state" => state = Some(value),
            b"kind" => kind = Some(value),
            b"progress" => progress = Some(value),
            _ => {}
        }
    }
    let state = match state.ok_or(Rejected::NoState)? {
        b"idle" => ReportState::Idle,
        b"working" => ReportState::Working,
        b"done" => ReportState::Done,
        b"blocked" => ReportState::Blocked,
        b"error" => ReportState::Error,
        b"clear" => ReportState::Clear,
        _ => return Err(Rejected::NoState),
    };
    // Only an absent `id` means the root; a present one must be valid.
    if let Some(v) = id {
        if !id_is_valid(v) {
            return Err(Rejected::BadId);
        }
    }
    let kind = match (state, kind) {
        (ReportState::Blocked, Some(b"permission")) => Some(OscBlockedKind::Permission),
        (ReportState::Blocked, Some(b"question")) => Some(OscBlockedKind::Question),
        (ReportState::Blocked, Some(b"auth")) => Some(OscBlockedKind::Auth),
        _ => None,
    };
    let progress = match state {
        ReportState::Working | ReportState::Blocked => progress.and_then(parse_progress),
        _ => None,
    };
    Ok(Report { id, state, kind, progress })
}

// ── The records ────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

impl RecordState {
    /// Fold order: blocked > working > error > done > idle.
    fn tier(self) -> u8 {
        match self {
            RecordState::Blocked => 4,
            RecordState::Working => 3,
            RecordState::Error => 2,
            RecordState::Done => 1,
            RecordState::Idle => 0,
        }
    }

    /// How long a record in this state is shown without a new report.
    fn show_for(self) -> Option<Duration> {
        match self {
            RecordState::Working | RecordState::Blocked => Some(BUSY_SHOW_FOR),
            RecordState::Done | RecordState::Error => Some(FINISHED_SHOW_FOR),
            RecordState::Idle => None,
        }
    }

    fn is_finished(self) -> bool {
        matches!(self, RecordState::Done | RecordState::Error)
    }
}

#[derive(Clone, Debug)]
struct Record {
    /// Keyed hash of the full id (the root's is the hash of "").
    id_hash: u64,
    /// Keyed hashes of every prefix of the id, the id itself last
    /// (`a`, `a/b`, `a/b/c`); empty for the root.
    prefixes: Vec<u64>,
    state: RecordState,
    kind: Option<OscBlockedKind>,
    progress: Option<u8>,
    updated_at: Instant,
    lru_seq: u64,
    /// Not shown (its show time ran out, or the person dismissed it),
    /// until the record is replaced or cleared.
    hidden: bool,
}

/// One session's protocol records. Ids are kept only as hashes keyed per
/// table, so a record can't be matched to text outside this process.
pub struct Osc7501Table {
    keys: RandomState,
    records: Vec<Record>,
    seq: u64,
}

impl Default for Osc7501Table {
    fn default() -> Self {
        Self { keys: RandomState::new(), records: Vec::new(), seq: 0 }
    }
}

impl Osc7501Table {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    fn hash(&self, path: &[u8]) -> u64 {
        self.keys.hash_one(path)
    }

    fn prefixes_of(&self, id: &[u8]) -> Vec<u64> {
        let mut out = Vec::with_capacity(MAX_DEPTH);
        for (i, b) in id.iter().enumerate() {
            if *b == b'/' {
                out.push(self.hash(&id[..i]));
            }
        }
        out.push(self.hash(id));
        out
    }

    /// Apply one validated report at `now`.
    pub fn apply(&mut self, r: &Report<'_>, now: Instant) {
        let state = match r.state {
            ReportState::Clear => {
                match r.id {
                    None => self.records.clear(),
                    Some(id) => {
                        let h = self.hash(id);
                        self.records.retain(|rec| !rec.prefixes.contains(&h));
                    }
                }
                return;
            }
            ReportState::Idle => RecordState::Idle,
            ReportState::Working => RecordState::Working,
            ReportState::Done => RecordState::Done,
            ReportState::Blocked => RecordState::Blocked,
            ReportState::Error => RecordState::Error,
        };
        self.seq += 1;
        let id_hash = self.hash(r.id.unwrap_or_default());
        if let Some(rec) = self.records.iter_mut().find(|rec| rec.id_hash == id_hash) {
            // Replace the whole record (keys the report left out are gone).
            rec.state = state;
            rec.kind = r.kind;
            rec.progress = r.progress;
            rec.updated_at = now;
            rec.lru_seq = self.seq;
            rec.hidden = false;
            return;
        }
        if self.records.len() >= MAX_RECORDS {
            if let Some(oldest) = self.records.iter().enumerate().min_by_key(|(_, rec)| rec.lru_seq).map(|(i, _)| i) {
                self.records.swap_remove(oldest);
            }
        }
        let prefixes = r.id.map(|id| self.prefixes_of(id)).unwrap_or_default();
        self.records.push(Record {
            id_hash,
            prefixes,
            state,
            kind: r.kind,
            progress: r.progress,
            updated_at: now,
            lru_seq: self.seq,
            hidden: false,
        });
    }

    /// OSC 133 `A` (a shell prompt): `working` and `blocked` records go;
    /// `done`, `error` and `idle` stay.
    pub fn prompt_start(&mut self) {
        self.records.retain(|rec| !matches!(rec.state, RecordState::Working | RecordState::Blocked));
    }

    /// `state=clear` with no id, or RIS: every record goes.
    pub fn clear_all(&mut self) {
        self.records.clear();
    }

    /// Hide every record whose show time ran out at `now` (they stay
    /// records). True when one was hidden.
    pub fn hide_expired(&mut self, now: Instant) -> bool {
        let mut hid = false;
        for rec in self.records.iter_mut().filter(|r| !r.hidden) {
            if rec.state.show_for().is_some_and(|d| now.saturating_duration_since(rec.updated_at) >= d) {
                rec.hidden = true;
                hid = true;
            }
        }
        hid
    }

    /// The person is back at the terminal: `done` and `error` records stop
    /// showing (they stay records). True when one was hidden.
    pub fn dismiss_finished(&mut self) -> bool {
        let mut hid = false;
        for rec in self.records.iter_mut().filter(|r| !r.hidden && r.state.is_finished()) {
            rec.hidden = true;
            hid = true;
        }
        hid
    }

    /// When the next shown record's show time runs out.
    pub fn next_expiry(&self) -> Option<Instant> {
        self.records.iter().filter(|r| !r.hidden).filter_map(|r| r.state.show_for().map(|d| r.updated_at + d)).min()
    }

    /// Fold the shown records: blocked > working > error > done > idle,
    /// the most recently updated record of the top state. Idle (or
    /// nothing shown) is no hint.
    pub fn fold(&self) -> Option<OscHint> {
        let top = self.records.iter().filter(|r| !r.hidden).max_by_key(|r| (r.state.tier(), r.lru_seq))?;
        let state = match top.state {
            RecordState::Blocked => OscHintState::Waiting,
            RecordState::Working => OscHintState::Working,
            RecordState::Error => OscHintState::Error,
            RecordState::Done => OscHintState::Done,
            RecordState::Idle => return None,
        };
        Some(OscHint { state, kind: top.kind, progress: top.progress })
    }

    /// Whether any shown record is `done` or `error`.
    fn shows_finished(&self) -> bool {
        self.records.iter().any(|r| !r.hidden && r.state.is_finished())
    }
}

// ── Frames from a byte stream ──────────────────────────────────────────

/// One status-relevant frame.
#[derive(Debug, PartialEq, Eq)]
pub enum ScanEvent<'a> {
    /// `OSC 7501 ; <payload>`: the payload, not yet validated.
    Report(&'a [u8]),
    /// `OSC 7501 ; ?`: a feature query. Passive mode answers nothing.
    Query,
    /// `OSC 133 ; A`: a shell prompt started.
    PromptStart,
    /// `ESC c`: full terminal reset.
    Ris,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScanState {
    Ground,
    /// After `ESC`.
    Esc,
    /// After `ESC ]`, reading the OSC number.
    OscNum,
    /// Reading an OSC 7501 / 133 payload.
    OscBody,
    /// Reading any other OSC (nothing kept).
    OscSkip,
    /// An `ESC` inside an OSC (`ESC \` ends it).
    OscEsc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OscKind {
    Status,
    Shell,
}

/// Finds OSC 7501, OSC 133 `A` and RIS frames in a terminal byte stream,
/// across read boundaries. Each frame carries the liveness of its first
/// byte (`ESC`). Keeps at most [`MAX_SEQUENCE`] bytes.
pub struct Scanner {
    st: ScanState,
    /// Liveness of the current frame's `ESC`.
    live: bool,
    /// Liveness of an `ESC` seen inside an OSC (it may start a new frame).
    esc_live: bool,
    /// Bytes of the current OSC frame so far, `ESC ]` included.
    len: usize,
    num: [u8; 8],
    num_len: usize,
    kind: Option<OscKind>,
    body: Vec<u8>,
}

impl Default for Scanner {
    fn default() -> Self {
        Self { st: ScanState::Ground, live: false, esc_live: false, len: 0, num: [0; 8], num_len: 0, kind: None, body: Vec::new() }
    }
}

impl Scanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop any frame in progress (a gap in the stream, a new stream).
    pub fn reset(&mut self) {
        self.st = ScanState::Ground;
        self.kind = None;
        self.body.clear();
    }

    /// Whether a frame is in progress.
    pub fn in_frame(&self) -> bool {
        self.st != ScanState::Ground
    }

    /// Scan `bytes`. An `ESC` at index `i` is live when `i >= live_from`
    /// (`usize::MAX`: nothing in this chunk is live). `out` gets each
    /// complete frame with its liveness.
    pub fn feed(&mut self, bytes: &[u8], live_from: usize, out: &mut impl FnMut(ScanEvent<'_>, bool)) {
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            match self.st {
                ScanState::Ground => match bytes[i..].iter().position(|c| *c == 0x1b) {
                    Some(j) => {
                        i += j;
                        self.live = i >= live_from;
                        self.st = ScanState::Esc;
                    }
                    None => return,
                },
                ScanState::Esc => self.on_esc(b, i >= live_from, out),
                ScanState::OscNum => {
                    self.len = self.len.saturating_add(1);
                    match b {
                        b'0'..=b'9' if self.num_len < self.num.len() => {
                            self.num[self.num_len] = b;
                            self.num_len += 1;
                        }
                        b';' => {
                            self.kind = match &self.num[..self.num_len] {
                                b"7501" => Some(OscKind::Status),
                                b"133" => Some(OscKind::Shell),
                                _ => None,
                            };
                            self.body.clear();
                            self.st = if self.kind.is_some() { ScanState::OscBody } else { ScanState::OscSkip };
                        }
                        _ => self.on_osc_byte(b, i >= live_from, ScanState::OscSkip, out),
                    }
                }
                ScanState::OscBody => {
                    self.len = self.len.saturating_add(1);
                    self.on_osc_byte(b, i >= live_from, ScanState::OscBody, out);
                }
                ScanState::OscSkip => {
                    self.len = self.len.saturating_add(1);
                    self.on_osc_byte(b, i >= live_from, ScanState::OscSkip, out);
                }
                ScanState::OscEsc => {
                    if b == b'\\' {
                        self.len = self.len.saturating_add(1);
                        self.finish(out);
                        self.st = ScanState::Ground;
                    } else {
                        // Not ST: the OSC is abandoned and that ESC starts
                        // a new escape; read this byte as its next one.
                        self.kind = None;
                        self.body.clear();
                        self.live = self.esc_live;
                        self.st = ScanState::Esc;
                        continue;
                    }
                }
            }
            i += 1;
        }
    }

    fn on_esc(&mut self, b: u8, here_live: bool, out: &mut impl FnMut(ScanEvent<'_>, bool)) {
        match b {
            b']' => {
                self.st = ScanState::OscNum;
                self.len = 2;
                self.num_len = 0;
                self.kind = None;
            }
            b'c' => {
                out(ScanEvent::Ris, self.live);
                self.st = ScanState::Ground;
            }
            // A new ESC restarts the escape.
            0x1b => self.live = here_live,
            _ => self.st = ScanState::Ground,
        }
    }

    /// A byte inside an OSC (number or payload): terminators, ignored
    /// controls, else `stay` (a payload byte is kept while under the cap).
    fn on_osc_byte(&mut self, b: u8, here_live: bool, stay: ScanState, out: &mut impl FnMut(ScanEvent<'_>, bool)) {
        match b {
            0x07 => {
                self.finish(out);
                self.st = ScanState::Ground;
            }
            0x18 | 0x1a => {
                self.kind = None;
                self.body.clear();
                self.st = ScanState::Ground;
            }
            0x1b => {
                self.esc_live = here_live;
                self.st = ScanState::OscEsc;
            }
            // The terminal ignores other C0 controls inside an OSC.
            0x00..=0x1f => self.st = stay,
            _ => {
                self.st = stay;
                if stay == ScanState::OscBody && self.len <= MAX_SEQUENCE {
                    self.body.push(b);
                }
            }
        }
    }

    fn finish(&mut self, out: &mut impl FnMut(ScanEvent<'_>, bool)) {
        let kind = self.kind.take();
        if self.len <= MAX_SEQUENCE {
            match kind {
                Some(OscKind::Status) if self.body == b"?" => out(ScanEvent::Query, self.live),
                Some(OscKind::Status) => out(ScanEvent::Report(&self.body), self.live),
                Some(OscKind::Shell) if self.body == b"A" || self.body.starts_with(b"A;") => out(ScanEvent::PromptStart, self.live),
                _ => {}
            }
        }
        self.body.clear();
    }
}

// ── One session's state ────────────────────────────────────────────────

/// The latest folded state of one session (what the daemon's observer
/// reads; a newer value replaces an older one unread).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OscSummary {
    /// Stream generation: bumped on every reattach, gap, stop and exit.
    /// A consumer ignores a summary older than one it already took.
    pub gen: u64,
    pub hint: Option<OscHint>,
    /// When a shown record's show time runs out (the observer's timer).
    pub next_expiry: Option<Instant>,
}

struct Inner {
    table: Osc7501Table,
    gen: u64,
}

/// One session's OSC 7501 state, shared by its IO loop (writes), the
/// daemon's observer (reads, timer) and keystrokes (dismissal).
pub struct OscStatus {
    /// An adopted session is not ready until its activity row was
    /// restored; a fresh spawn is ready from its first byte.
    ready: AtomicBool,
    /// Stopped or exited: nothing more is accepted.
    closed: AtomicBool,
    /// A `done` or `error` record is shown (a keystroke has work to do).
    shows_finished: AtomicBool,
    inner: Mutex<Inner>,
    tx: watch::Sender<OscSummary>,
}

impl OscStatus {
    pub fn new(ready: bool) -> Arc<Self> {
        let (tx, _rx) = watch::channel(OscSummary { gen: 0, hint: None, next_expiry: None });
        Arc::new(Self {
            ready: AtomicBool::new(ready),
            closed: AtomicBool::new(false),
            shows_finished: AtomicBool::new(false),
            inner: Mutex::new(Inner { table: Osc7501Table::new(), gen: 0 }),
            tx,
        })
    }

    /// The adopted session's activity row is restored: live reports count
    /// from here (frames already started stay dropped).
    pub fn mark_ready(&self) {
        self.ready.store(true, Ordering::Release);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Ready and not closed: a frame starting now may be applied.
    pub fn accepting(&self) -> bool {
        self.is_ready() && !self.is_closed()
    }

    /// A receiver of the latest summary (latest value: a full queue can
    /// never hold back the final clear).
    pub fn subscribe(&self) -> watch::Receiver<OscSummary> {
        self.tx.subscribe()
    }

    /// The current summary.
    pub fn summary(&self) -> OscSummary {
        self.tx.borrow().clone()
    }

    /// Publish the table's fold (only when it changed).
    fn publish(&self, inner: &mut Inner, now: Instant) {
        inner.table.hide_expired(now);
        let next = OscSummary { gen: inner.gen, hint: inner.table.fold(), next_expiry: inner.table.next_expiry() };
        self.shows_finished.store(inner.table.shows_finished(), Ordering::Release);
        self.tx.send_if_modified(|cur| {
            if *cur == next {
                return false;
            }
            *cur = next;
            true
        });
    }

    /// Apply one live frame at `now`. Malformed reports and queries change
    /// nothing (passive: no reply).
    fn apply(&self, ev: ScanEvent<'_>, now: Instant) {
        let mut inner = self.inner.lock();
        if self.is_closed() {
            return;
        }
        match ev {
            ScanEvent::Report(payload) => match parse_report(payload) {
                Ok(r) => inner.table.apply(&r, now),
                Err(_) => return,
            },
            ScanEvent::Query => return,
            ScanEvent::PromptStart => inner.table.prompt_start(),
            ScanEvent::Ris => inner.table.clear_all(),
        }
        self.publish(&mut inner, now);
    }

    /// The observer's timer: hide records whose show time ran out.
    pub fn expire(&self, now: Instant) {
        let mut inner = self.inner.lock();
        self.publish(&mut inner, now);
    }

    /// A keystroke from a person: shown `done` / `error` records stop
    /// showing. Cheap when there are none.
    pub fn dismiss_finished(&self, now: Instant) {
        if !self.shows_finished.load(Ordering::Acquire) {
            return;
        }
        let mut inner = self.inner.lock();
        if inner.table.dismiss_finished() {
            self.publish(&mut inner, now);
        }
    }

    /// A new stream replaced the old one. `lost`: bytes between them were
    /// lost, so every record goes.
    fn new_stream(&self, lost: bool, now: Instant) {
        let mut inner = self.inner.lock();
        inner.gen += 1;
        if lost {
            inner.table.clear_all();
        }
        self.publish(&mut inner, now);
    }

    /// A status frame was dropped (not live): what it would have changed
    /// is unknown, so no older record is trusted either.
    fn invalidate(&self, now: Instant) {
        let mut inner = self.inner.lock();
        if inner.table.is_empty() {
            return;
        }
        inner.gen += 1;
        inner.table.clear_all();
        self.publish(&mut inner, now);
    }

    /// Stop or exit: nothing more is accepted and the hint clears.
    /// Idempotent.
    pub fn close(&self) {
        let mut inner = self.inner.lock();
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        inner.gen += 1;
        inner.table.clear_all();
        self.publish(&mut inner, Instant::now());
    }

    /// Records held (tests).
    pub fn records(&self) -> usize {
        self.inner.lock().table.len()
    }
}

// ── One IO loop's view ─────────────────────────────────────────────────

/// The scanner plus the live fence for one session's IO loop. Owned by
/// the IO thread; [`OscStatus`] is the shared half.
pub struct OscTap {
    scanner: Scanner,
    status: Arc<OscStatus>,
    /// Stream offset below which nothing is live (the adoption replay's
    /// end, or a reattached stream's backlog end).
    fence_until: u64,
}

impl OscTap {
    /// `fence_until`: 0 for a fresh spawn (live from its first byte), the
    /// attach's end offset for an adoption.
    pub fn new(status: Arc<OscStatus>, fence_until: u64) -> Self {
        Self { scanner: Scanner::new(), status, fence_until }
    }

    pub fn status(&self) -> &Arc<OscStatus> {
        &self.status
    }

    /// Scan `bytes`, which start at stream offset `pos`. `replaying`: the
    /// adoption replay (never live).
    pub fn feed(&mut self, pos: u64, bytes: &[u8], replaying: bool) {
        if !self.scanner.in_frame() && !bytes.contains(&0x1b) {
            return;
        }
        let live_from = if replaying || !self.status.accepting() {
            usize::MAX
        } else {
            usize::try_from(self.fence_until.saturating_sub(pos)).unwrap_or(usize::MAX)
        };
        let status = &self.status;
        let now = Instant::now();
        // Frames come out in stream order, so a dropped one invalidates the
        // table right where it sits: a live frame later in the same read
        // (past the fence) still counts.
        self.scanner.feed(bytes, live_from, &mut |ev, live| {
            if live {
                status.apply(ev, now);
            } else if !matches!(ev, ScanEvent::Query) {
                status.invalidate(now);
            }
        });
    }

    /// A new stream was attached (post-exec reattach, overrun recovery).
    /// Its bytes below `end` were written while nobody read them: they are
    /// fenced like a replay. `lost`: it does not continue where the old one
    /// stopped.
    pub fn reattach(&mut self, lost: bool, end: u64) {
        self.scanner.reset();
        self.fence_until = end;
        self.status.new_stream(lost, Instant::now());
    }

    /// The loop is stopping or the child exited (before anything can go
    /// live on the way out).
    pub fn close(&mut self) {
        self.scanner.reset();
        self.status.close();
    }
}

#[cfg(test)]
#[path = "osc_status_tests.rs"]
mod tests;
