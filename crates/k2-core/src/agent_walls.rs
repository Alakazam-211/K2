//! Agent walls, record mode (0.47.1, `plan-0471-agent-walls` W-B): what the
//! walls around every agent session WOULD refuse, kept so the owner (and the
//! soak review) can see it before anything is refused.
//!
//! **Record mode refuses nothing.** Where the server supports it (our
//! provisioning's marker) and the owner hasn't decided, every agent
//! session, job run and published service gets its own root-owned scope,
//! and every place a wall would say no (a bound passport from the wrong
//! process, the owner token from inside an agent's scope, a kernel check)
//! writes one entry here and lets the call through. The owner's
//! `agent isolation layout on` is the enforcing form (as before); `off`
//! turns both off.
//!
//! **What an entry holds:** the agent (its workspace id), the kind of wall,
//! and *what* (a route path or a short reason). Never a token, a secret, a
//! query string or a file's contents: [`sanitize_what`] keeps a path's shape
//! only (no query, long ids folded to `<id>`), so a value can't reach the
//! file even if a caller passes one.
//!
//! **The store** (`~/.k2/agents/walls-record.jsonl`, owner-only, capped at
//! [`MAX_BYTES`] with one older copy): counts are kept per hour in memory
//! and written as `count` lines (the change since the last write) by
//! [`flush`] (the daemon's tick, a status read, the hour turning). The
//! first time an (agent, kind, what) is seen in an hour a `first` line is
//! written at once, and [`record`] adds one audit row for it, so a burst
//! is one line, not thousands. Totals are the sum of the `count` lines
//! plus what's still in memory ([`summary`]).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// The file's name under `~/.k2/agents`.
pub const FILE: &str = "walls-record.jsonl";
/// The live file's cap; at the cap it becomes `<file>.1` (the one older
/// copy kept) and a new file starts.
pub const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The longest `what` kept (after [`sanitize_what`]).
pub const WHAT_MAX: usize = 160;
/// A path segment this long of id-like characters is folded to `<id>`
/// (tokens, uuids, session ids: never kept, and they'd split the counts).
pub const ID_FOLD_LEN: usize = 24;
/// The audit event of the first sighting per (agent, kind, what) per hour.
pub const AUDIT_EVENT: &str = "agent.walls_would_refuse";
/// How many rows [`Summary::top`] keeps.
pub const TOP_MAX: usize = 50;

/// Which wall would have refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A session's bound passport presented on the session socket from a
    /// process outside its agent's scope.
    PassportPeer,
    /// A bound passport over loopback TCP that isn't the session socket's
    /// own forward.
    PassportTcp,
    /// The owner token used by a process inside an agent's scope or cgroup
    /// (TCP, the vault socket, the cell socket).
    OwnerToken,
    /// The root helper didn't place a record-mode session: it ran unplaced
    /// (record mode degrades; never beside the terminal device rule).
    Degraded,
    /// The vault socket's person check: a process in an agent's scope that
    /// has no session in its environment and isn't below K2 (record mode
    /// takes it as before the scope; enforce refuses it).
    VaultPerson,
    /// Kernel checks in record mode (the root helper's counters): a Unix
    /// stream connect outside the agent's own sockets.
    KernelUnixConnect,
    /// ... a Unix datagram send outside them.
    KernelUnixSend,
    /// ... a pty another agent made, opened by name.
    KernelPty,
    /// ... the terminal device rule.
    KernelDevice,
}

impl Kind {
    pub const ALL: [Kind; 9] = [
        Kind::PassportPeer,
        Kind::PassportTcp,
        Kind::OwnerToken,
        Kind::Degraded,
        Kind::VaultPerson,
        Kind::KernelUnixConnect,
        Kind::KernelUnixSend,
        Kind::KernelPty,
        Kind::KernelDevice,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::PassportPeer => "passport_peer",
            Kind::PassportTcp => "passport_tcp",
            Kind::OwnerToken => "owner_token",
            Kind::Degraded => "degraded",
            Kind::VaultPerson => "vault_person",
            Kind::KernelUnixConnect => "kernel_unix_connect",
            Kind::KernelUnixSend => "kernel_unix_send",
            Kind::KernelPty => "kernel_pty",
            Kind::KernelDevice => "kernel_device",
        }
    }

    /// In plain words, for status and help.
    pub fn words(self) -> &'static str {
        match self {
            Kind::PassportPeer => "a session's passport used from another process",
            Kind::PassportTcp => "a session's passport sent over TCP instead of its socket",
            Kind::OwnerToken => "the owner token used from inside an agent's session",
            Kind::Degraded => "a session that ran without its own scope (the root helper didn't place it)",
            Kind::VaultPerson => "a program in an agent's scope taken for a person at the vault socket",
            Kind::KernelUnixConnect => "a Unix socket connect outside the agent's own sockets",
            Kind::KernelUnixSend => "a Unix datagram sent outside the agent's own sockets",
            Kind::KernelPty => "another agent's terminal opened",
            Kind::KernelDevice => "a terminal device outside the session's own",
        }
    }
}

/// How the walls run on this server now (set by the daemon at boot and
/// when the owner changes the layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// No scopes for unfenced sessions (no marker, the owner's off, Linux
    /// only, or the root helper can't place them).
    Off,
    /// Every agent session scoped; would-refusals recorded, nothing refused.
    Record,
    /// The owner turned scopes on: bound passports enforced (as before).
    Enforce,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Record => "record",
            Mode::Enforce => "enforce",
        }
    }
}

static MODE: Mutex<(Mode, Option<String>)> = Mutex::new((Mode::Off, None));

/// The daemon: the mode now and, when off, why (shown in status).
pub fn set_mode(mode: Mode, why_off: Option<String>) {
    *MODE.lock().unwrap_or_else(|e| e.into_inner()) = (mode, why_off);
}

/// The mode now ([`Mode::Off`] until the daemon sets it).
pub fn mode() -> Mode {
    MODE.lock().unwrap_or_else(|e| e.into_inner()).0
}

/// Why the walls are off, when they are.
pub fn why_off() -> Option<String> {
    MODE.lock().unwrap_or_else(|e| e.into_inner()).1.clone()
}

/// Agent scopes are placed and NOT in record mode (the owner turned them
/// on): what the agents nft table, the kernel checks' default and the
/// terminal device mode follow. Record mode's scopes never bring those on.
pub fn enforcing_scopes() -> bool {
    enforcing_scopes_from(crate::agent_scope::scope_placement(), mode())
}

/// Pure: [`enforcing_scopes`] over the placement and the mode.
pub fn enforcing_scopes_from(placing: bool, mode: Mode) -> bool {
    placing && mode != Mode::Record
}

/// Record mode now: a wall that would refuse records instead
/// ([`crate::agent_walls`]).
pub fn recording() -> bool {
    mode() == Mode::Record
}

// ── the kernel checks' record enrolment (protocol 26) ──────────────────

/// The owner's status line when the root helper answers that its record
/// programs were loaded by an earlier helper (they load at the next load).
pub const RECORD_OFF_UPDATED: &str = "Recording is off: the root helper was updated";

/// The helper's answer (prefix) for programs an earlier helper loaded.
pub const EARLIER_HELPER_ANSWER: &str = "off: loaded by an earlier helper";

/// What one record enrolment (`agents scope … open record`) answered in its
/// `badge` field. Never an error: the scope is placed either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordEnrol {
    /// Enrolled (counted, never refused).
    Added,
    /// The helper's programs came from an earlier helper: recording waits
    /// for the next load ([`RECORD_OFF_UPDATED`]).
    HelperUpdated,
    /// Off for another reason (the helper's words after `off: `).
    Off(String),
}

/// Pure: a record enrolment's `badge` answer. `None` (no field) reads as
/// off: the helper didn't enrol it.
pub fn classify_record_answer(badge: Option<&str>) -> RecordEnrol {
    match badge.map(str::trim) {
        Some(b) if b.starts_with(EARLIER_HELPER_ANSWER) => RecordEnrol::HelperUpdated,
        Some(b) if b.starts_with("off:") => RecordEnrol::Off(b.trim_start_matches("off:").trim().to_string()),
        Some("") | None => RecordEnrol::Off("the root helper didn't say".into()),
        Some(_) => RecordEnrol::Added,
    }
}

static LAST_ENROL: Mutex<Option<RecordEnrol>> = Mutex::new(None);

/// The placement path: what the latest record enrolment answered.
pub fn note_record_answer(badge: Option<&str>) {
    *LAST_ENROL.lock().unwrap_or_else(|e| e.into_inner()) = Some(classify_record_answer(badge));
}

/// Pure: the owner's status line for a record enrolment's answer (`None`
/// once enrolled).
pub fn record_line_for(e: &RecordEnrol) -> Option<String> {
    match e {
        RecordEnrol::Added => None,
        RecordEnrol::HelperUpdated => Some(RECORD_OFF_UPDATED.to_string()),
        RecordEnrol::Off(why) => Some(format!("Recording is off: {why}")),
    }
}

/// The status line now, from the latest record enrolment (`None` before
/// any, or once enrolled).
pub fn record_line() -> Option<String> {
    LAST_ENROL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(record_line_for)
}

/// One would-refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen<'a> {
    /// The agent (its workspace id; [`crate::agent_cgroup::valid_ws`]).
    pub ws: &'a str,
    pub kind: Kind,
    /// A route path or a short reason; [`sanitize_what`] is applied.
    pub what: &'a str,
}

/// Pure: `what` reduced to a shape that can't carry a value. The query and
/// fragment are dropped; only `[A-Za-z0-9/_.:@ -]` is kept (anything else
/// becomes `_`); a word (between `/` and spaces) of [`ID_FOLD_LEN`] or more
/// id-like characters becomes `<id>`; at most [`WHAT_MAX`] characters. Empty
/// becomes `-`.
pub fn sanitize_what(what: &str) -> String {
    let head = what.split(['?', '#']).next().unwrap_or("");
    let kept: String = head
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "/_.:@ -".contains(c) { c } else { '_' })
        .collect();
    // Each word of each path segment ("Bearer <token>" is two words).
    let fold = |w: &str| {
        let id_like = w.len() >= ID_FOLD_LEN && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if id_like { "<id>".to_string() } else { w.to_string() }
    };
    let folded: Vec<String> = kept.split('/').map(|seg| seg.split(' ').map(fold).collect::<Vec<_>>().join(" ")).collect();
    let mut out = folded.join("/").trim().to_string();
    if out.len() > WHAT_MAX {
        out.truncate(WHAT_MAX);
    }
    if out.is_empty() {
        out.push('-');
    }
    out
}

/// Pure: the hour a unix time falls in (its first second).
pub fn hour_of(at: u64) -> u64 {
    at - at % 3600
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// One line of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Line {
    /// The first sighting of a key in an hour (written at once).
    First { v: u32, at: u64, ws: String, kind: Kind, what: String },
    /// How many more were seen in `hour` since the last count line.
    Count { v: u32, hour: u64, ws: String, kind: Kind, what: String, n: u64 },
}

type Key = (String, Kind, String);

#[derive(Debug, Default)]
struct State {
    /// The hour the pending counts belong to.
    hour: u64,
    /// Keys seen this hour (a `first` line written for each).
    seen: std::collections::BTreeSet<Key>,
    /// Counts not yet written.
    pending: BTreeMap<Key, u64>,
}

/// What [`Store::note`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Noted {
    /// The first sighting of this key this hour (a `first` line was written).
    pub first_this_hour: bool,
}

/// The record store at one path (the daemon's is [`global`]; tests make
/// their own).
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    state: Mutex<State>,
}

impl Store {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Store { path: path.into(), state: Mutex::new(State::default()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn rotated(&self) -> PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(".1");
        PathBuf::from(p)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Count one would-refusal at `at`. `Err` when the agent id can't be one
    /// (nothing counted) or the file can't be written.
    pub fn note(&self, seen: Seen<'_>, at: u64) -> Result<Noted, String> {
        self.note_n(seen, 1, at)
    }

    /// Count `n` at once (the root helper's kernel counters, read by the
    /// daemon's tick). `n == 0` counts nothing.
    pub fn note_n(&self, seen: Seen<'_>, n: u64, at: u64) -> Result<Noted, String> {
        let ws = seen.ws.trim();
        if !crate::agent_cgroup::valid_ws(ws) {
            return Err(format!("{ws:?} isn't an agent's workspace id"));
        }
        if n == 0 {
            return Ok(Noted { first_this_hour: false });
        }
        let key: Key = (ws.to_string(), seen.kind, sanitize_what(seen.what));
        let mut st = self.lock();
        let hour = hour_of(at);
        let mut lines = Vec::new();
        if st.hour != hour {
            lines.extend(drain(&mut st));
            st.seen.clear();
            st.hour = hour;
        }
        let first = st.seen.insert(key.clone());
        if first {
            lines.push(Line::First { v: 1, at, ws: key.0.clone(), kind: key.1, what: key.2.clone() });
        }
        *st.pending.entry(key).or_insert(0) += n;
        if !lines.is_empty() {
            self.append(&lines)?;
        }
        Ok(Noted { first_this_hour: first })
    }

    /// Write the pending counts as `count` lines.
    pub fn flush(&self) -> Result<(), String> {
        let mut st = self.lock();
        let lines = drain(&mut st);
        if lines.is_empty() {
            return Ok(());
        }
        self.append(&lines)
    }

    fn append(&self, lines: &[Line]) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
        if std::fs::metadata(&self.path).map(|m| m.len() >= MAX_BYTES).unwrap_or(false) {
            std::fs::rename(&self.path, self.rotated()).map_err(|e| format!("rotate {}: {e}", self.path.display()))?;
        }
        let mut text = String::new();
        for l in lines {
            text.push_str(&serde_json::to_string(l).map_err(|e| format!("encode: {e}"))?);
            text.push('\n');
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&self.path).map_err(|e| format!("open {}: {e}", self.path.display()))?;
        f.write_all(text.as_bytes()).map_err(|e| format!("write {}: {e}", self.path.display()))
    }

    /// Totals from the file (the older copy and the live one) plus what's
    /// pending. Unreadable or malformed lines are counted in
    /// [`Summary::unreadable_lines`], never silently dropped.
    pub fn summary(&self) -> Summary {
        let mut s = Summary::default();
        let mut rows: BTreeMap<Key, (u64, u64)> = BTreeMap::new();
        for p in [self.rotated(), self.path.clone()] {
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            for raw in text.lines().filter(|l| !l.trim().is_empty()) {
                match serde_json::from_str::<Line>(raw) {
                    Ok(Line::Count { hour, ws, kind, what, n, .. }) => {
                        let r = rows.entry((ws, kind, what)).or_insert((0, 0));
                        r.0 += n;
                        r.1 = r.1.max(hour);
                    }
                    Ok(Line::First { at, ws, kind, what, .. }) => {
                        let r = rows.entry((ws, kind, what)).or_insert((0, 0));
                        r.1 = r.1.max(hour_of(at));
                    }
                    Err(_) => s.unreadable_lines += 1,
                }
            }
        }
        let st = self.lock();
        for (k, n) in &st.pending {
            let r = rows.entry(k.clone()).or_insert((0, 0));
            r.0 += n;
            r.1 = r.1.max(st.hour);
        }
        drop(st);
        let mut top: Vec<Row> = Vec::new();
        for ((ws, kind, what), (n, last_hour)) in rows {
            s.total += n;
            *s.by_kind.entry(kind).or_insert(0) += n;
            *s.by_agent.entry(ws.clone()).or_default().entry(kind).or_insert(0) += n;
            top.push(Row { ws, kind, what, n, last_hour });
        }
        top.sort_by(|a, b| b.n.cmp(&a.n).then(b.last_hour.cmp(&a.last_hour)).then_with(|| (&a.ws, a.kind, &a.what).cmp(&(&b.ws, b.kind, &b.what))));
        top.truncate(TOP_MAX);
        s.top = top;
        s
    }
}

fn drain(st: &mut State) -> Vec<Line> {
    let hour = st.hour;
    std::mem::take(&mut st.pending)
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|((ws, kind, what), n)| Line::Count { v: 1, hour, ws, kind, what, n })
        .collect()
}

/// One (agent, kind, what) and its total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub ws: String,
    pub kind: Kind,
    pub what: String,
    pub n: u64,
    /// The last hour it was seen in (unix seconds).
    pub last_hour: u64,
}

/// Totals for status and the soak review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub total: u64,
    pub by_kind: BTreeMap<Kind, u64>,
    pub by_agent: BTreeMap<String, BTreeMap<Kind, u64>>,
    /// The largest rows, at most [`TOP_MAX`].
    pub top: Vec<Row>,
    pub unreadable_lines: u64,
}

// ── the daemon's store ──────────────────────────────────────────────────

/// `~/.k2/agents/walls-record.jsonl`.
pub fn default_path() -> PathBuf {
    crate::paths::k2_home().join("agents").join(FILE)
}

static GLOBAL: Mutex<Option<std::sync::Arc<Store>>> = Mutex::new(None);

/// The daemon's store, at [`default_path`] (made again if the home moved,
/// as in tests that point `$HOME` elsewhere).
pub fn global() -> std::sync::Arc<Store> {
    let path = default_path();
    let mut g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_ref() {
        Some(s) if s.path() == path => s.clone(),
        _ => {
            let s = std::sync::Arc::new(Store::at(path));
            *g = Some(s.clone());
            s
        }
    }
}

/// Record one would-refusal in the daemon's store. The first sighting of
/// an (agent, kind, what) in an hour also writes one audit row
/// ([`AUDIT_EVENT`]). Never refuses anything and never panics; a failure
/// to write is one WARN line in the log and the `Err` for callers that
/// test it.
pub fn record(seen: Seen<'_>) -> Result<Noted, String> {
    let r = global().note(seen, now());
    match &r {
        Ok(n) if n.first_this_hour => {
            let detail = format!("{} {}", seen.kind.as_str(), sanitize_what(seen.what));
            crate::auth_audit::record(&crate::auth_audit::AuditEvent::new(AUDIT_EVENT, seen.ws.trim(), detail, mode().as_str(), "-", "daemon"));
        }
        Ok(_) => {}
        Err(e) => crate::log_debug!("[agents] WARN walls record ({}): {e}", seen.kind.as_str()),
    }
    r
}

/// Record `n` at once (the kernel counters).
pub fn record_n(seen: Seen<'_>, n: u64) -> Result<Noted, String> {
    let r = global().note_n(seen, n, now());
    if let Err(e) = &r {
        crate::log_debug!("[agents] WARN walls record ({}): {e}", seen.kind.as_str());
    }
    r
}

/// Write the daemon's pending counts (its tick, and before a status read).
pub fn flush() -> Result<(), String> {
    global().flush()
}

/// The daemon's totals.
pub fn summary() -> Summary {
    global().summary()
}

/// The status block: the mode, why it's off, and the totals.
pub fn status_json() -> serde_json::Value {
    let s = summary();
    serde_json::json!({
        "mode": mode().as_str(),
        "whyOff": why_off(),
        "recordingLine": record_line(),
        "wouldRefuse": s,
        "refusesNothing": mode() != Mode::Enforce,
    })
}

#[cfg(test)]
#[path = "agent_walls_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "agent_walls_degrade_tests.rs"]
mod degrade_tests;