//! The evidence store (pack §2.1–§2.7, B-1).
//!
//! ```text
//! ~/.k2/compliance/                 0700
//!   compliance.db                   0600, SQLite (WAL), own user_version
//!   blobs/sha256/<aa>/<64-hex>      0600, raw evidence bytes
//! ```
//!
//! `compliance.db` is its own file (like `apps/app-audit.db`), opened the way
//! `app_audit::open` opens its file: owner-only, WAL, 5 s busy timeout and a
//! `PRAGMA user_version` ladder that refuses a newer file. It takes no
//! `drizzle_sql` number. It also runs with `secure_delete=ON`, so a purge
//! leaves no deleted bytes in free pages.
//!
//! Nothing here is called while compliance is off: [`Store::open`] creates
//! the folder, and only a persisted run, a prune or a purge opens it.
//!
//! Blobs are written once (temp file in the same folder, fsync, rename,
//! folder fsync) and never rewritten. They are stored uncompressed, so
//! anyone can re-hash them with `shasum -a 256`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{Area, Outcome, RunState, SourceKind, Status, SubjectKind, Trigger};
use crate::brand::PRODUCT_NAME;

/// `PRAGMA user_version` of a current file.
pub const SCHEMA_VERSION: i64 = 2;
/// The database file inside the store folder.
pub const DB_FILE: &str = "compliance.db";
/// Evidence is kept at least this many days, whatever the setting (§2.6).
pub const MIN_RETENTION_DAYS: u32 = 365;
/// A run-log warning when the store folder is above this (§2.6).
pub const STORE_WARN_BYTES: u64 = 1 << 30;
/// A pending purge expires after 10 minutes (§2.7).
pub const PURGE_TTL_MS: i64 = 10 * 60 * 1000;
/// A purge note is at most this many characters (§2.7).
pub const PURGE_NOTE_MAX_CHARS: usize = 200;
/// Reason on a check whose evidence a purge removed (§2.7 "After").
pub const PURGED_REASON: &str = "Evidence was removed by a purge. Run the checks again.";
/// Temp blob files start with this; a crash can leave one, [`Store::open`]
/// removes it once it is older than [`TMP_SWEEP_AGE`].
const TMP_PREFIX: &str = ".tmp-";
/// A temp blob file younger than this may be a live write (this process or
/// another: the daemon and a CLI-side open share the folder), so the sweep
/// leaves it. A blob write takes well under a second.
pub(crate) const TMP_SWEEP_AGE: std::time::Duration = std::time::Duration::from_secs(3600);
const DAY_MS: i64 = 86_400_000;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS compliance_runs (
  run_id TEXT PRIMARY KEY,
  "trigger" TEXT NOT NULL,
  triggered_by TEXT NOT NULL,
  scope TEXT NOT NULL,
  started_at INTEGER NOT NULL,
  finished_at INTEGER,
  state TEXT NOT NULL,
  collectors_ok INTEGER NOT NULL DEFAULT 0,
  collectors_failed INTEGER NOT NULL DEFAULT 0,
  k2_version TEXT NOT NULL,
  server_id TEXT NOT NULL,
  note TEXT
);
CREATE INDEX IF NOT EXISTS compliance_runs_started ON compliance_runs (started_at);
CREATE TABLE IF NOT EXISTS compliance_evidence (
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES compliance_runs (run_id),
  collector_id TEXT NOT NULL,
  collector_version INTEGER NOT NULL,
  area TEXT NOT NULL,
  query TEXT NOT NULL,
  source_kind TEXT NOT NULL,
  source_ref TEXT NOT NULL,
  collected_at INTEGER NOT NULL,
  stale_after INTEGER NOT NULL,
  window_start INTEGER,
  window_end INTEGER,
  outcome TEXT NOT NULL,
  error TEXT,
  raw_sha256 TEXT,
  raw_size INTEGER,
  raw_media_type TEXT,
  facts_json TEXT NOT NULL,
  redactions_json TEXT NOT NULL,
  self_reported INTEGER NOT NULL DEFAULT 0,
  label TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS compliance_evidence_collector_at ON compliance_evidence (collector_id, collected_at DESC);
CREATE INDEX IF NOT EXISTS compliance_evidence_blob ON compliance_evidence (raw_sha256);
CREATE TABLE IF NOT EXISTS compliance_results (
  run_id TEXT NOT NULL,
  check_id TEXT NOT NULL,
  subject_kind TEXT NOT NULL,
  subject_id TEXT NOT NULL,
  subject_name TEXT NOT NULL,
  subject_owner TEXT,
  status TEXT NOT NULL,
  reason TEXT NOT NULL,
  fix TEXT,
  evidence_id TEXT,
  related_evidence_json TEXT NOT NULL,
  self_reported INTEGER NOT NULL DEFAULT 0,
  collected_at INTEGER NOT NULL,
  stale_after INTEGER NOT NULL,
  PRIMARY KEY (run_id, check_id, subject_kind, subject_id)
);
CREATE INDEX IF NOT EXISTS compliance_results_check_at ON compliance_results (check_id, collected_at DESC);
CREATE INDEX IF NOT EXISTS compliance_results_evidence ON compliance_results (evidence_id);
CREATE TABLE IF NOT EXISTS compliance_purges (
  purge_id TEXT PRIMARY KEY,
  at INTEGER NOT NULL,
  "by" TEXT NOT NULL,
  via_owner_token INTEGER NOT NULL,
  reason_code TEXT NOT NULL,
  note TEXT,
  collector_id TEXT,
  evidence_ids_json TEXT NOT NULL,
  blob_sha256_json TEXT NOT NULL,
  counts_json TEXT NOT NULL,
  state TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  done_at INTEGER,
  run_id TEXT
);
"#;

/// Tests: the v1 schema, to build a file from before 0.46.20.
#[cfg(test)]
pub(crate) const SCHEMA_V1_FOR_TESTS: &str = SCHEMA_V1;

/// v2 (0.46.20): what each run saw of the login store. NULL on runs from
/// before v2 (and when the daemon didn't read it): neither seen nor unseen.
const SCHEMA_V2: &str = r#"
ALTER TABLE compliance_runs ADD COLUMN store_seen INTEGER;
ALTER TABLE compliance_runs ADD COLUMN claim_seen INTEGER;
"#;

/// A store error. Its text names no evidence content.
#[derive(Debug)]
pub enum StoreError {
    Db(rusqlite::Error),
    Io(std::io::Error),
    /// The file is from a newer K2.
    NewerSchema(i64),
    /// A blob's bytes don't hash to its name.
    CorruptBlob(String),
    /// The file's tables don't match its version in a way the upgrade can
    /// repair, so it won't guess.
    SchemaMismatch(String),
    /// A database step of [`Store::open`] failed; `stage` names the step.
    Open { stage: &'static str, source: rusqlite::Error },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Db(e) => write!(f, "compliance store: {e}"),
            StoreError::Io(e) => write!(f, "compliance store: {e}"),
            StoreError::NewerSchema(v) => write!(
                f,
                "compliance.db is schema {v}; this {PRODUCT_NAME} knows {SCHEMA_VERSION} (update {PRODUCT_NAME})"
            ),
            StoreError::CorruptBlob(h) => write!(f, "compliance store: blob {h} doesn't match its hash"),
            StoreError::SchemaMismatch(m) => write!(f, "compliance store: {m}"),
            StoreError::Open { stage, source } => write!(f, "compliance store: {stage}: {source}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Db(e)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// One `compliance_runs` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRow {
    pub run_id: String,
    pub trigger: Trigger,
    /// `daemon` | `owner-token` | `login:<name>`
    pub triggered_by: String,
    /// `all` or one check id.
    pub scope: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub state: RunState,
    pub collectors_ok: u32,
    pub collectors_failed: u32,
    pub k2_version: String,
    pub server_id: String,
    pub note: Option<String>,
}

/// One `compliance_evidence` row.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRow {
    pub id: String,
    pub run_id: String,
    pub collector_id: String,
    pub collector_version: u32,
    pub area: Area,
    pub query: String,
    pub source_kind: SourceKind,
    pub source_ref: String,
    pub collected_at: i64,
    pub stale_after: i64,
    pub window_start: Option<i64>,
    pub window_end: Option<i64>,
    pub outcome: Outcome,
    /// Fixed code + message only (R-9).
    pub error: Option<String>,
    pub raw_sha256: Option<String>,
    pub raw_size: Option<i64>,
    pub raw_media_type: Option<String>,
    pub facts: Value,
    pub redactions: Vec<String>,
    pub self_reported: bool,
    pub label: String,
}

/// One `compliance_results` row, with the producing collector's id and
/// version (joined from its evidence) for the staleness rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredResult {
    pub run_id: String,
    pub check_id: String,
    pub subject_kind: SubjectKind,
    pub subject_id: String,
    pub subject_name: String,
    pub subject_owner: Option<String>,
    /// As computed at collect time; [`super::view::effective_status`] applies
    /// staleness on read.
    pub status: Status,
    pub reason: String,
    pub fix: Option<String>,
    /// None only on a purge placeholder.
    pub evidence_id: Option<String>,
    pub related_evidence: Vec<String>,
    pub self_reported: bool,
    pub collected_at: i64,
    pub stale_after: i64,
    pub collector_id: Option<String>,
    pub collector_version: Option<u32>,
}

/// What a prune removed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    pub run_id: String,
    pub evidence: u64,
    pub results: u64,
    pub blobs: u64,
}

/// The evidence store.
pub struct Store {
    root: PathBuf,
    conn: Connection,
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", ulid::Ulid::new())
}

/// `sha256(bytes)` as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug)]
struct BadWire(String);
impl std::fmt::Display for BadWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown value {:?}", self.0)
    }
}
impl std::error::Error for BadWire {}

fn wire<T>(row: &Row, idx: usize, parse: fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    let s: String = row.get(idx)?;
    parse(&s).ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(BadWire(s))))
}

fn json_col<T: serde::de::DeserializeOwned>(row: &Row, idx: usize) -> rusqlite::Result<T> {
    let s: String = row.get(idx)?;
    serde_json::from_str(&s)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e)))
}

/// Write `bytes` as `dir/name` once: temp file in `dir`, fsync, rename,
/// folder fsync. `crash_after` (tests) stops after that many bytes, as a
/// crash would: no cleanup, no rename.
fn write_blob_atomic(dir: &Path, name: &str, bytes: &[u8], crash_after: Option<usize>) -> std::io::Result<()> {
    let tmp = dir.join(format!("{TMP_PREFIX}{name}-{}", uuid::Uuid::new_v4().simple()));
    let mut f = crate::private_fs::create_new_private_file(&tmp)?;
    if let Some(n) = crash_after {
        f.write_all(&bytes[..n.min(bytes.len())])?;
        return Err(std::io::Error::other("simulated crash"));
    }
    let res = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        #[cfg(test)]
        blob_write_hook(dir);
        std::fs::rename(&tmp, dir.join(name))
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res?;
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Tests: run a hook between a blob's temp write and its rename, for blob
/// folders under the given root (tests run in parallel; each has its own).
#[cfg(test)]
#[allow(clippy::type_complexity)]
pub(crate) static BLOB_WRITE_HOOK: std::sync::Mutex<Option<(PathBuf, Box<dyn Fn(&Path) + Send>)>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
fn blob_write_hook(dir: &Path) {
    let g = BLOB_WRITE_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((root, hook)) = g.as_ref() {
        if dir.starts_with(root) {
            hook(dir);
        }
    }
}

/// Tests: every run-row finish fails for stores under the given root.
#[cfg(test)]
pub(crate) static FINISH_RUN_FAILS: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn finish_run_fails(root: &Path) -> bool {
    FINISH_RUN_FAILS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|r| root.starts_with(r))
}

/// A blob shard folder's name: two lowercase hex digits.
fn is_shard_name(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether a temp file last written at `mtime_secs` is a crash's leftover
/// (older than [`TMP_SWEEP_AGE`]); a time in the future is not.
fn temp_is_stale(mtime_secs: i64, now: std::time::SystemTime) -> bool {
    let Ok(now) = now.duration_since(std::time::UNIX_EPOCH) else { return false };
    let age = i64::try_from(now.as_secs()).unwrap_or(i64::MAX).saturating_sub(mtime_secs);
    age > TMP_SWEEP_AGE.as_secs() as i64
}

/// Remove stale temp files directly in one shard folder. Unix: the folder is
/// held open (`O_NOFOLLOW`, so a symlink in its place is refused) and each
/// name is checked with `fstatat(AT_SYMLINK_NOFOLLOW)` and removed with
/// `unlinkat` on that folder: only a regular file, never a symlink's target,
/// never a folder, never deeper.
#[cfg(unix)]
fn sweep_temp_in(shard: &Path, now: std::time::SystemTime) {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(dir) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(shard)
    else {
        return;
    };
    #[cfg(test)]
    sweep_open_hook(shard);
    // The names come from the folder already open (never the path again,
    // so a folder swapped in after the open is never listed).
    for name in names_in(&dir) {
        if !name.as_bytes().starts_with(TMP_PREFIX.as_bytes()) {
            continue;
        }
        let Ok(c) = std::ffi::CString::new(name.as_bytes()) else { continue };
        // SAFETY: a zeroed `stat` is a valid out-buffer; `c` is a NUL-ended name.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(dir.as_raw_fd(), c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
            continue;
        }
        if st.st_mode & libc::S_IFMT != libc::S_IFREG || !temp_is_stale(i64::from(st.st_mtime), now) {
            continue;
        }
        // SAFETY: as above; flags 0 removes a file entry only (never a folder).
        unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), 0) };
    }
}

/// The entry names in an open folder, read through a duplicate of its
/// descriptor (`fdopendir`), never by path. `.` and `..` are left out.
#[cfg(unix)]
fn names_in(dir: &std::fs::File) -> Vec<std::ffi::OsString> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let mut out = Vec::new();
    // SAFETY: a duplicate of a descriptor this function borrows; on success
    // `fdopendir` owns it and `closedir` closes it, on failure it is closed
    // here. `readdir` entries are read before the next call.
    unsafe {
        let fd = libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
        if fd < 0 {
            return out;
        }
        let dp = libc::fdopendir(fd);
        if dp.is_null() {
            libc::close(fd);
            return out;
        }
        libc::rewinddir(dp);
        loop {
            let e = libc::readdir(dp);
            if e.is_null() {
                break;
            }
            let name = std::ffi::CStr::from_ptr((*e).d_name.as_ptr()).to_bytes();
            if name != b"." && name != b".." {
                out.push(std::ffi::OsStr::from_bytes(name).to_os_string());
            }
        }
        libc::closedir(dp);
    }
    out
}

/// Tests: runs between the sweep's open of a shard folder and its listing,
/// for shards under the given root.
#[cfg(all(test, unix))]
#[allow(clippy::type_complexity)]
pub(crate) static SWEEP_OPEN_HOOK: std::sync::Mutex<Option<(PathBuf, Box<dyn Fn(&Path) + Send>)>> = std::sync::Mutex::new(None);

#[cfg(all(test, unix))]
fn sweep_open_hook(shard: &Path) {
    let g = SWEEP_OPEN_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((root, hook)) = g.as_ref() {
        if shard.starts_with(root) {
            hook(shard);
        }
    }
}

/// Elsewhere: `symlink_metadata` (no link followed), a regular file only.
#[cfg(not(unix))]
fn sweep_temp_in(shard: &Path, now: std::time::SystemTime) {
    let Ok(names) = std::fs::read_dir(shard) else { return };
    for f in names.flatten() {
        if !f.file_name().to_string_lossy().starts_with(TMP_PREFIX) {
            continue;
        }
        let p = f.path();
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if !m.file_type().is_file() {
            continue;
        }
        let secs = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(i64::MAX, |d| d.as_secs() as i64);
        if temp_is_stale(secs, now) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

const RUN_COLS: &str =
    r#"run_id, "trigger", triggered_by, scope, started_at, finished_at, state, collectors_ok, collectors_failed, k2_version, server_id, note"#;

fn run_from_row(r: &Row) -> rusqlite::Result<RunRow> {
    Ok(RunRow {
        run_id: r.get(0)?,
        trigger: wire(r, 1, Trigger::from_wire)?,
        triggered_by: r.get(2)?,
        scope: r.get(3)?,
        started_at: r.get(4)?,
        finished_at: r.get(5)?,
        state: wire(r, 6, RunState::from_wire)?,
        collectors_ok: r.get(7)?,
        collectors_failed: r.get(8)?,
        k2_version: r.get(9)?,
        server_id: r.get(10)?,
        note: r.get(11)?,
    })
}

const EVIDENCE_COLS: &str = "id, run_id, collector_id, collector_version, area, query, source_kind, source_ref, \
     collected_at, stale_after, window_start, window_end, outcome, error, raw_sha256, raw_size, raw_media_type, \
     facts_json, redactions_json, self_reported, label";

fn evidence_from_row(r: &Row) -> rusqlite::Result<EvidenceRow> {
    Ok(EvidenceRow {
        id: r.get(0)?,
        run_id: r.get(1)?,
        collector_id: r.get(2)?,
        collector_version: r.get(3)?,
        area: wire(r, 4, Area::from_wire)?,
        query: r.get(5)?,
        source_kind: wire(r, 6, SourceKind::from_wire)?,
        source_ref: r.get(7)?,
        collected_at: r.get(8)?,
        stale_after: r.get(9)?,
        window_start: r.get(10)?,
        window_end: r.get(11)?,
        outcome: wire(r, 12, Outcome::from_wire)?,
        error: r.get(13)?,
        raw_sha256: r.get(14)?,
        raw_size: r.get(15)?,
        raw_media_type: r.get(16)?,
        facts: json_col(r, 17)?,
        redactions: json_col(r, 18)?,
        self_reported: r.get(19)?,
        label: r.get(20)?,
    })
}

const RESULT_COLS: &str = "r.run_id, r.check_id, r.subject_kind, r.subject_id, r.subject_name, r.subject_owner, \
     r.status, r.reason, r.fix, r.evidence_id, r.related_evidence_json, r.self_reported, r.collected_at, \
     r.stale_after, e.collector_id, e.collector_version";

fn result_from_row(r: &Row) -> rusqlite::Result<StoredResult> {
    Ok(StoredResult {
        run_id: r.get(0)?,
        check_id: r.get(1)?,
        subject_kind: wire(r, 2, SubjectKind::from_wire)?,
        subject_id: r.get(3)?,
        subject_name: r.get(4)?,
        subject_owner: r.get(5)?,
        status: wire(r, 6, Status::from_wire)?,
        reason: r.get(7)?,
        fix: r.get(8)?,
        evidence_id: r.get(9)?,
        related_evidence: json_col(r, 10)?,
        self_reported: r.get(11)?,
        collected_at: r.get(12)?,
        stale_after: r.get(13)?,
        collector_id: r.get(14)?,
        collector_version: r.get(15)?,
    })
}

fn insert_result_on(conn: &Connection, r: &StoredResult) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO compliance_results (run_id, check_id, subject_kind, subject_id, subject_name, subject_owner, \
         status, reason, fix, evidence_id, related_evidence_json, self_reported, collected_at, stale_after) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            r.run_id,
            r.check_id,
            r.subject_kind.as_str(),
            r.subject_id,
            r.subject_name,
            r.subject_owner,
            r.status.as_str(),
            r.reason,
            r.fix,
            r.evidence_id,
            serde_json::to_string(&r.related_evidence).unwrap_or_else(|_| "[]".into()),
            r.self_reported,
            r.collected_at,
            r.stale_after,
        ],
    )?;
    Ok(())
}

fn insert_evidence_on(conn: &Connection, e: &EvidenceRow) -> rusqlite::Result<()> {
    conn.execute(
        &format!("INSERT INTO compliance_evidence ({EVIDENCE_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)"),
        params![
            e.id,
            e.run_id,
            e.collector_id,
            e.collector_version,
            e.area.as_str(),
            e.query,
            e.source_kind.as_str(),
            e.source_ref,
            e.collected_at,
            e.stale_after,
            e.window_start,
            e.window_end,
            e.outcome.as_str(),
            e.error,
            e.raw_sha256,
            e.raw_size,
            e.raw_media_type,
            e.facts.to_string(),
            serde_json::to_string(&e.redactions).unwrap_or_else(|_| "[]".into()),
            e.self_reported,
            e.label,
        ],
    )?;
    Ok(())
}

fn insert_run_on(conn: &Connection, r: &RunRow) -> rusqlite::Result<()> {
    conn.execute(
        &format!("INSERT INTO compliance_runs ({RUN_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"),
        params![
            r.run_id,
            r.trigger.as_str(),
            r.triggered_by,
            r.scope,
            r.started_at,
            r.finished_at,
            r.state.as_str(),
            r.collectors_ok,
            r.collectors_failed,
            r.k2_version,
            r.server_id,
            r.note,
        ],
    )?;
    Ok(())
}

/// How long an open waits for another opener's lock.
const OPEN_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The columns v2 adds to `compliance_runs`.
const V2_RUN_COLUMNS: [&str; 2] = ["store_seen", "claim_seen"];

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`migrate`] on this thread set a stuck file's
    /// version 1 to 2. Two first opens at once must never need it.
    pub(crate) static REPAIRS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Bring `conn` to [`SCHEMA_VERSION`]; a newer file is refused.
///
/// The whole ladder runs under one write lock (`BEGIN IMMEDIATE`), with the
/// version read again inside it, so two first opens at once (turning
/// compliance on: the route and the scheduler's first run) upgrade the file
/// once. The version is never lowered. A file an earlier build left with
/// both v2 columns at version 1 is set to 2; any other mismatch is refused.
pub fn migrate(conn: &Connection) -> Result<()> {
    // A current file needs nothing, so it takes no write lock.
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if v > SCHEMA_VERSION {
        return Err(StoreError::NewerSchema(v));
    }
    if v == SCHEMA_VERSION {
        return Ok(());
    }
    // Wait for another opener's lock rather than fail at once.
    let busy_ms: i64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
    if busy_ms <= 0 {
        conn.busy_timeout(OPEN_BUSY_TIMEOUT)?;
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let upgraded = (|| -> Result<()> {
        let from: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if from > SCHEMA_VERSION {
            return Err(StoreError::NewerSchema(from));
        }
        if from < 1 {
            conn.execute_batch(SCHEMA_V1)?;
            conn.execute_batch("PRAGMA user_version = 1")?;
        }
        if from < 2 {
            // Look before adding: which v2 columns are already there?
            let mut present: Vec<(String, String)> = Vec::new();
            let mut stmt = conn.prepare("SELECT name, type FROM pragma_table_info('compliance_runs')")?;
            let cols = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for col in cols {
                let (name, ty) = col?;
                if V2_RUN_COLUMNS.contains(&name.as_str()) {
                    present.push((name, ty));
                }
            }
            drop(stmt);
            if present.is_empty() {
                conn.execute_batch(SCHEMA_V2)?;
            } else if from == 1
                && present.len() == V2_RUN_COLUMNS.len()
                && present.iter().all(|(_, ty)| ty.eq_ignore_ascii_case("INTEGER"))
            {
                // An earlier 0.46.20 build could add both columns and then
                // have a second opener set the version back to 1. The columns
                // are right and no data changes; only the number is behind.
                eprintln!("[compliance] compliance.db had the version 2 columns at version 1; set it to version 2");
                #[cfg(test)]
                REPAIRS.with(|c| c.set(c.get() + 1));
            } else {
                let found: Vec<String> = present.iter().map(|(n, t)| format!("{n} {t}")).collect();
                return Err(StoreError::SchemaMismatch(format!(
                    "compliance.db is at version {from} but compliance_runs already has {}; expected none of {}, or both as INTEGER at version 1",
                    found.join(", "),
                    V2_RUN_COLUMNS.join(" and "),
                )));
            }
            conn.execute_batch("PRAGMA user_version = 2")?;
        }
        Ok(())
    })();
    match upgraded {
        Ok(()) => conn.execute_batch("COMMIT")?,
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    Ok(())
}

/// What the kept runs say about the login store ([`runs_saw_login_store`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunsSaw {
    /// A kept run saw the login store or its claim record.
    Seen,
    /// No kept run saw it. A v1 file (before 0.46.20) recorded nothing, so
    /// it reads this way too (Steward, 0.46.20: accepted).
    NotSeen,
    /// Something is at compliance.db's path that can't be read as a store:
    /// a folder, a link, a file that can't be opened, read or locked past
    /// the busy timeout, a corrupt one, or an emptied one (a store this code
    /// opened is never at version 0). Fail closed: treated as seen, but the
    /// card says the record can't be read (Steward S1, 0.46.20).
    Unreadable,
}

/// compliance.db's path for SQLite, with the folders above the store's own
/// folder resolved. SQLite's no-follow refuses a link anywhere in the path,
/// so a home reached through one (K5's `~/.k2` after a switch moved it to
/// `~/.k5`, a home folder that is a link, macOS's `/var`) could never open
/// its store. The store's folder and compliance.db are left as they are:
/// a link planted at either is still refused.
fn db_path_for_sqlite(root: &Path) -> std::io::Result<PathBuf> {
    let db = root.join(DB_FILE);
    match (root.parent(), root.file_name()) {
        (Some(up), Some(name)) if !up.as_os_str().is_empty() => Ok(std::fs::canonicalize(up)?.join(name).join(DB_FILE)),
        _ => Ok(db),
    }
}

/// What a run kept in the store at `root` saw of the login store or its
/// claim record. `None` only when nothing is at compliance.db's path. Read
/// only, and never through a link: nothing is created, upgraded or swept.
pub fn runs_saw_login_store(root: &Path) -> Option<RunsSaw> {
    let db = root.join(DB_FILE);
    match std::fs::symlink_metadata(&db) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Ok(m) if m.is_file() => {}
        _ => return Some(RunsSaw::Unreadable),
    }
    let Ok(at) = db_path_for_sqlite(root) else { return Some(RunsSaw::Unreadable) };
    let read = || -> rusqlite::Result<RunsSaw> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(&at, flags)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v == 0 {
            return Ok(RunsSaw::Unreadable);
        }
        if v < 2 {
            return Ok(RunsSaw::NotSeen);
        }
        let seen: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM compliance_runs WHERE store_seen = 1 OR claim_seen = 1)", [], |r| r.get(0))?;
        Ok(if seen { RunsSaw::Seen } else { RunsSaw::NotSeen })
    };
    Some(read().unwrap_or(RunsSaw::Unreadable))
}

impl Store {
    /// Open (and create or upgrade) the store at `root` (normally
    /// [`super::default_root`]). Creates the folder 0700 and the database
    /// 0600, and removes temp blob files a crash left (older than an hour).
    pub fn open(root: &Path) -> Result<Store> {
        crate::fs_atomic::create_private_dir_all(root)?;
        crate::private_fs::make_private_dir(root)?;
        let blobs = root.join("blobs").join("sha256");
        crate::fs_atomic::create_private_dir_all(&blobs)?;
        let db = root.join(DB_FILE);
        // Never through a link at compliance.db's path (Steward S6, 0.46.20).
        let at = |stage: &'static str| move |source: rusqlite::Error| StoreError::Open { stage, source };
        let conn = Connection::open_with_flags(db_path_for_sqlite(root)?, rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .map_err(at("open"))?;
        crate::private_fs::make_private_file(&db)?;
        // The busy timeout comes first, so every step below waits for
        // another opener rather than failing.
        conn.busy_timeout(OPEN_BUSY_TIMEOUT).map_err(at("busy_timeout"))?;
        // Two first opens at once both switch a new file to WAL. SQLite
        // returns SQLITE_BUSY at once (no busy wait) to the one that loses
        // the switch, so it tries again within the same timeout.
        let deadline = std::time::Instant::now() + OPEN_BUSY_TIMEOUT;
        loop {
            match conn.execute_batch("PRAGMA journal_mode = WAL;") {
                Err(e)
                    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                done => break done.map_err(at("journal_mode"))?,
            }
        }
        conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA secure_delete = ON;").map_err(at("pragmas"))?;
        migrate(&conn).map_err(|e| match e {
            StoreError::Db(source) => StoreError::Open { stage: "upgrade", source },
            other => other,
        })?;
        let store = Store { root: root.to_path_buf(), conn };
        store.sweep_temp_blobs();
        Ok(store)
    }

    /// Open the store only if it already exists (never creates it).
    pub fn open_existing(root: &Path) -> Result<Option<Store>> {
        if !root.join(DB_FILE).is_file() {
            return Ok(None);
        }
        Store::open(root).map(Some)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn blobs_dir(&self) -> PathBuf {
        self.root.join("blobs").join("sha256")
    }

    /// Where blob `sha256` lives; None for a name that isn't a hash.
    pub fn blob_path(&self, sha256: &str) -> Option<PathBuf> {
        is_hash(sha256).then(|| self.blobs_dir().join(&sha256[..2]).join(sha256))
    }

    /// Store `bytes` once, by hash; returns the hash. Identical content is
    /// one blob; an existing blob is never rewritten.
    pub fn put_blob(&self, bytes: &[u8]) -> Result<String> {
        self.put_blob_inner(bytes, None)
    }

    fn put_blob_inner(&self, bytes: &[u8], crash_after: Option<usize>) -> Result<String> {
        let hex = sha256_hex(bytes);
        let dir = self.blobs_dir().join(&hex[..2]);
        let path = dir.join(&hex);
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Ok(hex);
        }
        crate::fs_atomic::create_private_dir_all(&dir)?;
        write_blob_atomic(&dir, &hex, bytes, crash_after)?;
        Ok(hex)
    }

    /// Test hook: a blob write that "crashes" after `n` bytes.
    #[cfg(test)]
    pub(crate) fn put_blob_crashing(&self, bytes: &[u8], n: usize) -> Result<String> {
        self.put_blob_inner(bytes, Some(n))
    }

    /// A blob's bytes, checked against its hash. None when it isn't there.
    pub fn read_blob(&self, sha256: &str) -> Result<Option<Vec<u8>>> {
        let Some(path) = self.blob_path(sha256) else { return Ok(None) };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if sha256_hex(&bytes) != sha256 {
            return Err(StoreError::CorruptBlob(sha256.to_string()));
        }
        Ok(Some(bytes))
    }

    /// Every blob hash on disk.
    pub fn blob_hashes(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let Ok(top) = std::fs::read_dir(self.blobs_dir()) else { return Ok(out) };
        for d in top.flatten() {
            if !d.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            for f in std::fs::read_dir(d.path())?.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                if is_hash(&name) {
                    out.push(name);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// Remove temp blob files a crash left: only stale ones (another open's
    /// live write stays), only regular files directly in a real shard folder
    /// (a symlink or folder named like one is never followed or removed).
    fn sweep_temp_blobs(&self) {
        let now = std::time::SystemTime::now();
        let Ok(top) = std::fs::read_dir(self.blobs_dir()) else { return };
        for d in top.flatten() {
            if !d.file_type().is_ok_and(|t| t.is_dir()) || !is_shard_name(&d.file_name().to_string_lossy()) {
                continue;
            }
            sweep_temp_in(&d.path(), now);
        }
    }

    /// Bytes under the store folder (database, WAL and blobs).
    pub fn bytes_on_disk(&self) -> u64 {
        fn walk(p: &Path) -> u64 {
            let Ok(rd) = std::fs::read_dir(p) else { return 0 };
            rd.flatten()
                .map(|e| match e.file_type() {
                    Ok(t) if t.is_dir() => walk(&e.path()),
                    Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
                    _ => 0,
                })
                .sum()
        }
        walk(&self.root)
    }

    // ── runs ─────────────────────────────────────────────────────────

    pub fn insert_run(&self, r: &RunRow) -> Result<()> {
        insert_run_on(&self.conn, r)?;
        Ok(())
    }

    pub fn finish_run(
        &self,
        run_id: &str,
        finished_at: i64,
        state: RunState,
        ok: u32,
        failed: u32,
        note: Option<&str>,
    ) -> Result<()> {
        #[cfg(test)]
        if finish_run_fails(&self.root) {
            return Err(StoreError::Io(std::io::Error::other("test: the run row's write failed")));
        }
        self.conn.execute(
            "UPDATE compliance_runs SET finished_at = ?2, state = ?3, collectors_ok = ?4, collectors_failed = ?5, note = ?6 WHERE run_id = ?1",
            params![run_id, finished_at, state.as_str(), ok, failed, note],
        )?;
        Ok(())
    }

    pub fn run(&self, run_id: &str) -> Result<Option<RunRow>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {RUN_COLS} FROM compliance_runs WHERE run_id = ?1"), [run_id], run_from_row)
            .optional()?)
    }

    /// Newest first.
    pub fn runs(&self, limit: u32) -> Result<Vec<RunRow>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {RUN_COLS} FROM compliance_runs ORDER BY started_at DESC, run_id DESC LIMIT ?1"))?;
        let rows = st.query_map([limit], run_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The newest finished full run (scope `all`, a collector run).
    pub fn last_full_run(&self) -> Result<Option<RunRow>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    r#"SELECT {RUN_COLS} FROM compliance_runs WHERE scope = 'all' AND "trigger" IN ('schedule', 'startup', 'manual')
                       AND finished_at IS NOT NULL AND state != 'running' ORDER BY finished_at DESC LIMIT 1"#
                ),
                [],
                run_from_row,
            )
            .optional()?)
    }

    /// What a run saw of the login store (NULL: not read).
    pub fn record_run_seen(&self, run_id: &str, store_seen: Option<bool>, claim_seen: Option<bool>) -> Result<()> {
        self.conn.execute(
            "UPDATE compliance_runs SET store_seen = ?2, claim_seen = ?3 WHERE run_id = ?1",
            params![run_id, store_seen, claim_seen],
        )?;
        Ok(())
    }

    /// Runs left `running` by a daemon that stopped mid-run become `failed`.
    /// The first sweep after a start (S4, 0.46.20): only rows that started
    /// before this process's engine existed. A run of this process can't be
    /// one of them, so a read racing a run never fails a live one.
    pub fn mark_interrupted_before(&self, now_ms: i64, before_ms: i64) -> Result<usize> {
        Ok(self.conn.execute(
            r#"UPDATE compliance_runs SET state = 'failed', finished_at = ?1, note = '{"interrupted":true}' WHERE state = 'running' AND started_at < ?2"#,
            [now_ms, before_ms],
        )?)
    }

    pub fn mark_interrupted(&self, now_ms: i64) -> Result<usize> {
        Ok(self.conn.execute(
            r#"UPDATE compliance_runs SET state = 'failed', finished_at = ?1, note = '{"interrupted":true}' WHERE state = 'running'"#,
            [now_ms],
        )?)
    }

    // ── evidence and results ─────────────────────────────────────────

    pub fn insert_evidence(&self, e: &EvidenceRow) -> Result<()> {
        insert_evidence_on(&self.conn, e)?;
        Ok(())
    }

    pub fn insert_result(&self, r: &StoredResult) -> Result<()> {
        insert_result_on(&self.conn, r)?;
        Ok(())
    }

    /// One collector's evidence item and its results, in one transaction.
    pub fn write_collector(&self, e: &EvidenceRow, results: &[StoredResult]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        insert_evidence_on(&tx, e)?;
        for r in results {
            insert_result_on(&tx, r)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn evidence(&self, id: &str) -> Result<Option<EvidenceRow>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {EVIDENCE_COLS} FROM compliance_evidence WHERE id = ?1"), [id], evidence_from_row)
            .optional()?)
    }

    /// The newest evidence item of `collector_id` whose outcome is ok.
    pub fn latest_ok_evidence(&self, collector_id: &str) -> Result<Option<EvidenceRow>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {EVIDENCE_COLS} FROM compliance_evidence WHERE collector_id = ?1 AND outcome = 'ok' \
                     ORDER BY collected_at DESC, id DESC LIMIT 1"
                ),
                [collector_id],
                evidence_from_row,
            )
            .optional()?)
    }

    /// Every evidence row of a run.
    pub fn run_evidence(&self, run_id: &str) -> Result<Vec<EvidenceRow>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {EVIDENCE_COLS} FROM compliance_evidence WHERE run_id = ?1 ORDER BY collector_id"))?;
        let rows = st.query_map([run_id], evidence_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// What the card reads: for each check, the rows of the newest run that
    /// produced rows for it. A subject that left the newest run (an agent
    /// removed) drops off instead of lingering. Staleness is not applied
    /// here (see [`super::view`]).
    pub fn latest_results(&self) -> Result<Vec<StoredResult>> {
        let sql = format!(
            "WITH per_run AS ( \
               SELECT check_id, run_id, MAX(collected_at) AS at FROM compliance_results GROUP BY check_id, run_id \
             ), ranked AS ( \
               SELECT check_id, run_id, ROW_NUMBER() OVER (PARTITION BY check_id ORDER BY at DESC, run_id DESC) AS rn FROM per_run \
             ) \
             SELECT {RESULT_COLS} FROM compliance_results r \
             JOIN ranked k ON k.check_id = r.check_id AND k.run_id = r.run_id AND k.rn = 1 \
             LEFT JOIN compliance_evidence e ON e.id = r.evidence_id \
             ORDER BY r.check_id, r.subject_kind, r.subject_id"
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], result_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every result row of one run.
    pub fn run_results(&self, run_id: &str) -> Result<Vec<StoredResult>> {
        let sql = format!(
            "SELECT {RESULT_COLS} FROM compliance_results r LEFT JOIN compliance_evidence e ON e.id = r.evidence_id \
             WHERE r.run_id = ?1 ORDER BY r.check_id, r.subject_kind, r.subject_id"
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([run_id], result_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ── retention ────────────────────────────────────────────────────

    /// The daily prune (§2.6). Rows older than `max(365, retention_days)`
    /// go, except each collector's latest evidence item and the results that
    /// cite it; then blobs no row references. Writes a `prune` run row with
    /// the counts.
    pub fn prune(&self, now_ms: i64, retention_days: u32, k2_version: &str, server_id: &str) -> Result<PruneReport> {
        let days = i64::from(retention_days.max(MIN_RETENTION_DAYS));
        let cutoff = now_ms - days * DAY_MS;
        let run_id = new_id("cr_");
        let tx = self.conn.unchecked_transaction()?;
        insert_run_on(
            &tx,
            &RunRow {
                run_id: run_id.clone(),
                trigger: Trigger::Prune,
                triggered_by: "daemon".into(),
                scope: "all".into(),
                started_at: now_ms,
                finished_at: None,
                state: RunState::Running,
                collectors_ok: 0,
                collectors_failed: 0,
                k2_version: k2_version.into(),
                server_id: server_id.into(),
                note: None,
            },
        )?;
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS keep_ev (id TEXT PRIMARY KEY); DELETE FROM keep_ev;",
        )?;
        tx.execute(
            "INSERT INTO keep_ev (id) SELECT id FROM ( \
               SELECT id, ROW_NUMBER() OVER (PARTITION BY collector_id ORDER BY collected_at DESC, id DESC) AS rn \
               FROM compliance_evidence) WHERE rn = 1",
            [],
        )?;
        let results = tx.execute(
            "DELETE FROM compliance_results WHERE collected_at < ?1 \
             AND (evidence_id IS NULL OR evidence_id NOT IN (SELECT id FROM keep_ev))",
            [cutoff],
        )? as u64;
        let evidence = tx.execute(
            "DELETE FROM compliance_evidence WHERE collected_at < ?1 AND id NOT IN (SELECT id FROM keep_ev)",
            [cutoff],
        )? as u64;
        tx.execute_batch("DELETE FROM keep_ev;")?;
        tx.commit()?;
        let blobs = self.delete_unreferenced_blobs(None)?;
        let note = json!({"rows": evidence + results, "evidence": evidence, "results": results, "blobs": blobs});
        self.finish_run(&run_id, now_ms, RunState::Ok, 0, 0, Some(&note.to_string()))?;
        Ok(PruneReport { run_id, evidence, results, blobs })
    }

    fn referenced_blobs(&self) -> Result<BTreeSet<String>> {
        let mut st = self.conn.prepare("SELECT DISTINCT raw_sha256 FROM compliance_evidence WHERE raw_sha256 IS NOT NULL")?;
        let set = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<BTreeSet<_>>>()?;
        Ok(set)
    }

    /// Delete blobs no evidence row references (only `only`, when given).
    fn delete_unreferenced_blobs(&self, only: Option<&BTreeSet<String>>) -> Result<u64> {
        let referenced = self.referenced_blobs()?;
        let mut n = 0;
        for h in self.blob_hashes()? {
            if referenced.contains(&h) || only.is_some_and(|o| !o.contains(&h)) {
                continue;
            }
            if let Some(p) = self.blob_path(&h) {
                std::fs::remove_file(&p)?;
                n += 1;
            }
        }
        Ok(n)
    }

    // ── purge (storage side; the route and confirmation are B-4) ─────

    /// Record a pending purge (§2.7). The scope is resolved now and stored;
    /// a later confirm acts only on what is stored here.
    pub fn request_purge(&self, req: &PurgeRequest, now_ms: i64) -> std::result::Result<PurgeRecord, PurgeError> {
        let note = match &req.note {
            Some(n) => {
                let n: String = n.chars().filter(|c| !c.is_control()).collect();
                if n.chars().count() > PURGE_NOTE_MAX_CHARS {
                    return Err(PurgeError::NoteTooLong);
                }
                Some(n)
            }
            None => None,
        };
        let (ids, collector_id) = match &req.scope {
            PurgeScope::EvidenceIds(ids) => {
                let mut found = Vec::new();
                for id in ids {
                    if self.evidence(id)?.is_none() {
                        return Err(PurgeError::UnknownEvidence);
                    }
                    if !found.contains(id) {
                        found.push(id.clone());
                    }
                }
                (found, None)
            }
            PurgeScope::Collector(c) => {
                let mut st = self.conn.prepare("SELECT id FROM compliance_evidence WHERE collector_id = ?1 ORDER BY id")?;
                let ids = st.query_map([c], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                (ids, Some(c.clone()))
            }
        };
        if ids.is_empty() {
            return Err(PurgeError::EmptyScope);
        }
        let (all_ids, blobs, results) = self.purge_extent(&ids)?;
        let counts = PurgeCounts { evidence: all_ids.len() as u64, blobs: blobs.len() as u64, results };
        let rec = PurgeRecord {
            purge_id: new_id("cp_"),
            at: now_ms,
            by: req.by.clone(),
            via_owner_token: req.via_owner_token,
            reason: req.reason,
            note,
            collector_id,
            evidence_ids: ids,
            blob_sha256: blobs.into_iter().collect(),
            counts,
            state: PurgeState::AwaitingConfirmation,
            expires_at: now_ms + PURGE_TTL_MS,
            done_at: None,
            run_id: None,
        };
        self.conn.execute(
            r#"INSERT INTO compliance_purges (purge_id, at, "by", via_owner_token, reason_code, note, collector_id,
               evidence_ids_json, blob_sha256_json, counts_json, state, expires_at, done_at, run_id)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, NULL)"#,
            params![
                rec.purge_id,
                rec.at,
                rec.by,
                rec.via_owner_token,
                rec.reason.as_str(),
                rec.note,
                rec.collector_id,
                serde_json::to_string(&rec.evidence_ids).unwrap_or_default(),
                serde_json::to_string(&rec.blob_sha256).unwrap_or_default(),
                serde_json::to_string(&rec.counts).unwrap_or_default(),
                rec.state.as_str(),
                rec.expires_at,
            ],
        )?;
        Ok(rec)
    }

    /// The named ids plus every row sharing a blob with them; the blobs; and
    /// how many results cite any of them.
    fn purge_extent(&self, ids: &[String]) -> Result<(BTreeSet<String>, BTreeSet<String>, u64)> {
        let mut all: BTreeSet<String> = ids.iter().cloned().collect();
        let mut blobs = BTreeSet::new();
        for id in ids {
            if let Some(h) = self
                .conn
                .query_row("SELECT raw_sha256 FROM compliance_evidence WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0))
                .optional()?
                .flatten()
            {
                blobs.insert(h);
            }
        }
        for h in &blobs {
            let mut st = self.conn.prepare("SELECT id FROM compliance_evidence WHERE raw_sha256 = ?1")?;
            for id in st.query_map([h], |r| r.get::<_, String>(0))? {
                all.insert(id?);
            }
        }
        let mut results = 0u64;
        for id in &all {
            results += self.conn.query_row(
                "SELECT count(*) FROM compliance_results r WHERE r.evidence_id = ?1 \
                 OR EXISTS (SELECT 1 FROM json_each(r.related_evidence_json) j WHERE j.value = ?1)",
                [id],
                |r| r.get::<_, i64>(0),
            )? as u64;
        }
        Ok((all, blobs, results))
    }

    pub fn purge(&self, purge_id: &str) -> Result<Option<PurgeRecord>> {
        Ok(self
            .conn
            .query_row(
                r#"SELECT purge_id, at, "by", via_owner_token, reason_code, note, collector_id, evidence_ids_json,
                   blob_sha256_json, counts_json, state, expires_at, done_at, run_id FROM compliance_purges WHERE purge_id = ?1"#,
                [purge_id],
                |r| {
                    Ok(PurgeRecord {
                        purge_id: r.get(0)?,
                        at: r.get(1)?,
                        by: r.get(2)?,
                        via_owner_token: r.get(3)?,
                        reason: wire(r, 4, PurgeReason::from_wire)?,
                        note: r.get(5)?,
                        collector_id: r.get(6)?,
                        evidence_ids: json_col(r, 7)?,
                        blob_sha256: json_col(r, 8)?,
                        counts: json_col(r, 9)?,
                        state: wire(r, 10, PurgeState::from_wire)?,
                        expires_at: r.get(11)?,
                        done_at: r.get(12)?,
                        run_id: r.get(13)?,
                    })
                },
            )
            .optional()?)
    }

    /// Pending purges past their expiry become `expired` (nothing deleted).
    pub fn expire_purges(&self, now_ms: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE compliance_purges SET state = 'expired' WHERE state = 'awaiting_confirmation' AND expires_at < ?1",
            [now_ms],
        )?)
    }

    /// Carry out a confirmed purge (the caller has checked the Owner's
    /// in-person confirmation). Acts only on the stored scope: the stored
    /// evidence ids, every row sharing their blobs, those blobs, and the
    /// results citing them. Checks that lose their newest results read
    /// unknown ([`PURGED_REASON`]). Ends with a WAL checkpoint (TRUNCATE) so
    /// no deleted bytes stay in the WAL; `secure_delete` zeroes free pages.
    pub fn execute_purge(
        &self,
        purge_id: &str,
        now_ms: i64,
        k2_version: &str,
        server_id: &str,
    ) -> std::result::Result<PurgeRecord, PurgeError> {
        let rec = self.purge(purge_id)?.ok_or(PurgeError::NotFound)?;
        if rec.state != PurgeState::AwaitingConfirmation {
            return Err(PurgeError::NotPending(rec.state));
        }
        if now_ms > rec.expires_at {
            self.expire_purges(now_ms)?;
            return Err(PurgeError::Expired);
        }
        let (all_ids, mut blobs, _) = self.purge_extent(&rec.evidence_ids)?;
        blobs.extend(rec.blob_sha256.iter().cloned());
        // Same-content rows of the stored blobs (rows written since the request).
        let mut all_ids = all_ids;
        for h in &blobs {
            let mut st = self.conn.prepare("SELECT id FROM compliance_evidence WHERE raw_sha256 = ?1")?;
            for id in st.query_map([h], |r| r.get::<_, String>(0))? {
                all_ids.insert(id?);
            }
        }

        let run_id = new_id("cr_");
        let tx = self.conn.unchecked_transaction()?;
        insert_run_on(
            &tx,
            &RunRow {
                run_id: run_id.clone(),
                trigger: Trigger::Purge,
                triggered_by: rec.by.clone(),
                scope: "all".into(),
                started_at: now_ms,
                finished_at: None,
                state: RunState::Running,
                collectors_ok: 0,
                collectors_failed: 0,
                k2_version: k2_version.into(),
                server_id: server_id.into(),
                note: None,
            },
        )?;
        tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS purge_ev (id TEXT PRIMARY KEY); DELETE FROM purge_ev;")?;
        for id in &all_ids {
            tx.execute("INSERT OR IGNORE INTO purge_ev (id) VALUES (?1)", [id])?;
        }
        // The newest run per check, before deletion.
        let mut newest: BTreeMap<String, String> = BTreeMap::new();
        {
            let mut st = tx.prepare(
                "SELECT check_id, run_id FROM ( \
                   SELECT check_id, run_id, ROW_NUMBER() OVER (PARTITION BY check_id ORDER BY MAX(collected_at) DESC, run_id DESC) AS rn \
                   FROM compliance_results GROUP BY check_id, run_id) WHERE rn = 1",
            )?;
            for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
                let (c, r) = row?;
                newest.insert(c, r);
            }
        }
        let cites = |t: &str| {
            format!(
                "{t}.evidence_id IN (SELECT id FROM purge_ev) \
                 OR EXISTS (SELECT 1 FROM json_each({t}.related_evidence_json) j WHERE j.value IN (SELECT id FROM purge_ev))"
            )
        };
        let doomed: Vec<StoredResult> = {
            let mut st = tx.prepare(&format!(
                "SELECT {RESULT_COLS} FROM compliance_results r LEFT JOIN compliance_evidence e ON e.id = r.evidence_id WHERE {}",
                cites("r")
            ))?;
            let rows = st.query_map([], result_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let results = tx.execute(&format!("DELETE FROM compliance_results WHERE {}", cites("compliance_results")), [])? as u64;
        let evidence = tx.execute("DELETE FROM compliance_evidence WHERE id IN (SELECT id FROM purge_ev)", [])? as u64;
        tx.execute_batch("DELETE FROM purge_ev;")?;
        // Checks whose newest rows went now read unknown.
        for d in doomed.iter().filter(|d| newest.get(&d.check_id) == Some(&d.run_id)) {
            insert_result_on(
                &tx,
                &StoredResult {
                    run_id: run_id.clone(),
                    check_id: d.check_id.clone(),
                    subject_kind: d.subject_kind,
                    subject_id: d.subject_id.clone(),
                    subject_name: d.subject_name.clone(),
                    subject_owner: d.subject_owner.clone(),
                    status: Status::Unknown,
                    reason: PURGED_REASON.to_string(),
                    fix: None,
                    evidence_id: None,
                    related_evidence: Vec::new(),
                    self_reported: false,
                    collected_at: now_ms,
                    stale_after: now_ms + super::framework::DEFAULT_WINDOW.as_millis() as i64,
                    collector_id: None,
                    collector_version: None,
                },
            )
            .or_else(|e| match e {
                // Two doomed rows for one key in the newest run can't happen
                // (the key is the PK); keep the first if it ever does.
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => Ok(()),
                e => Err(e),
            })?;
        }
        let counts = PurgeCounts { evidence, blobs: 0, results };
        tx.execute(
            "UPDATE compliance_purges SET state = 'done', done_at = ?2, run_id = ?3, evidence_ids_json = ?4, blob_sha256_json = ?5 \
             WHERE purge_id = ?1",
            params![
                purge_id,
                now_ms,
                run_id,
                serde_json::to_string(&all_ids).unwrap_or_default(),
                serde_json::to_string(&blobs).unwrap_or_default(),
            ],
        )?;
        tx.commit()?;
        let blob_count = self.delete_unreferenced_blobs(Some(&blobs))?;
        let counts = PurgeCounts { blobs: blob_count, ..counts };
        self.conn.execute(
            "UPDATE compliance_purges SET counts_json = ?2 WHERE purge_id = ?1",
            params![purge_id, serde_json::to_string(&counts).unwrap_or_default()],
        )?;
        let note = json!({"purgeId": purge_id, "evidence": counts.evidence, "blobs": counts.blobs, "results": counts.results});
        self.finish_run(&run_id, now_ms, RunState::Ok, 0, 0, Some(&note.to_string()))?;
        self.checkpoint_truncate()?;
        Ok(self.purge(purge_id)?.ok_or(PurgeError::NotFound)?)
    }

    /// `PRAGMA wal_checkpoint(TRUNCATE)`.
    pub fn checkpoint_truncate(&self) -> Result<()> {
        self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }
}

/// What a purge names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PurgeScope {
    EvidenceIds(Vec<String>),
    /// Every evidence row of this collector.
    Collector(String),
}

super::wire_enum!(
    /// A purge's reason code (§2.7).
    PurgeReason {
        SecretValue => "secret_value",
        TypedPassword => "typed_password",
        CustomerData => "customer_data",
        Other => "other",
    }
);

super::wire_enum!(
    /// A purge's state (§2.7).
    PurgeState {
        AwaitingConfirmation => "awaiting_confirmation",
        Done => "done",
        Expired => "expired",
    }
);

/// A purge request, as the (Owner-only) route checked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurgeRequest {
    pub scope: PurgeScope,
    pub reason: PurgeReason,
    /// At most 200 characters; control characters are dropped.
    pub note: Option<String>,
    /// `login:<name>` or `owner-token`.
    pub by: String,
    pub via_owner_token: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct PurgeCounts {
    pub evidence: u64,
    pub blobs: u64,
    pub results: u64,
}

/// One `compliance_purges` row: ids, hashes, reason and counts; never
/// content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeRecord {
    pub purge_id: String,
    pub at: i64,
    pub by: String,
    pub via_owner_token: bool,
    pub reason: PurgeReason,
    pub note: Option<String>,
    pub collector_id: Option<String>,
    pub evidence_ids: Vec<String>,
    pub blob_sha256: Vec<String>,
    pub counts: PurgeCounts,
    pub state: PurgeState,
    pub expires_at: i64,
    pub done_at: Option<i64>,
    pub run_id: Option<String>,
}

#[derive(Debug)]
pub enum PurgeError {
    NotFound,
    NotPending(PurgeState),
    Expired,
    EmptyScope,
    UnknownEvidence,
    NoteTooLong,
    Store(StoreError),
}

impl std::fmt::Display for PurgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PurgeError::NotFound => f.write_str("no such purge"),
            PurgeError::NotPending(s) => write!(f, "the purge is {s}, not awaiting confirmation"),
            PurgeError::Expired => f.write_str("the purge expired; ask again"),
            PurgeError::EmptyScope => f.write_str("nothing to purge"),
            PurgeError::UnknownEvidence => f.write_str("unknown evidence id"),
            PurgeError::NoteTooLong => write!(f, "the note is longer than {PURGE_NOTE_MAX_CHARS} characters"),
            PurgeError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PurgeError {}

impl From<StoreError> for PurgeError {
    fn from(e: StoreError) -> Self {
        PurgeError::Store(e)
    }
}

impl From<rusqlite::Error> for PurgeError {
    fn from(e: rusqlite::Error) -> Self {
        PurgeError::Store(StoreError::Db(e))
    }
}
