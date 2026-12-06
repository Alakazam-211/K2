//! Antigravity (`agy`) token counts for the ledger
//! (research-antigravity-usage-v1 §4B).
//!
//! agy keeps one SQLite file per conversation under
//! `~/.gemini/antigravity-cli/conversations/<id>.db` (and the same layout
//! under `antigravity` / `antigravity-ide`). Each holds protobuf blobs with
//! the token usage per step and per generation. This module reads them:
//!
//! - **Only while "Read Antigravity token history" is on** ([`enabled`],
//!   the `usageAntigravityTokens` setting, off by default). Off, no root is
//!   listed and no file is opened.
//! - **Read-only.** Each file is opened `mode=ro` with a 100 ms busy
//!   timeout, read in one short read transaction, and closed. Never written
//!   to and never locked for writing, so agy carries on undisturbed.
//! - **Unknown formats are skipped, never fatal.** A file with the
//!   conversation tables whose blobs don't decode, or whose columns are not
//!   the ones we know, comes back as [`ReadError`]; the scan logs it, counts
//!   it and keeps going.
//! - **No network, no credentials, no message text.** Only counts, model
//!   ids and names, ids used to drop duplicates, and times leave a blob.
//!
//! The field map, the model-id table and the price mapping follow T3 Code's
//! reader (`apps/server/src/provider/Drivers/antigravityUsageReader.ts` at
//! `bbc36b3569`, MIT, © 2026 T3 Tools Inc.; see NOTICE.md). The decoder is
//! our own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use super::parse::Draft;

/// The ledger's harness name for Antigravity rows (the `agy` binary).
pub const HARNESS: &str = "agy";

/// agy's app-data folders under `~/.gemini`, each with `conversations/`.
pub const DATA_DIRS: [&str; 3] = ["antigravity-cli", "antigravity", "antigravity-ide"];

// ── The switch ──────────────────────────────────────────────────────

static ENABLED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    static PIN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Mirror the persisted `usageAntigravityTokens` setting (boot, every
/// settings write and reset).
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// "Read Antigravity token history" is on. Off by default.
pub fn enabled() -> bool {
    #[cfg(test)]
    if let Some(on) = PIN.with(|p| p.get()) {
        return on;
    }
    ENABLED.load(Ordering::Relaxed)
}

/// Test pin for this thread (the switch reads `on` until the guard drops).
#[cfg(test)]
pub(crate) fn pin(on: bool) -> PinGuard {
    let prev = PIN.with(|p| p.replace(Some(on)));
    PinGuard { prev }
}

#[cfg(test)]
pub(crate) struct PinGuard {
    prev: Option<bool>,
}

#[cfg(test)]
impl Drop for PinGuard {
    fn drop(&mut self) {
        PIN.with(|p| p.set(self.prev));
    }
}

/// Every agy conversations folder under `home` (whether or not it exists).
pub fn conversation_dirs(home: &Path) -> Vec<PathBuf> {
    DATA_DIRS.iter().map(|d| home.join(".gemini").join(d).join("conversations")).collect()
}

// ── Protobuf ────────────────────────────────────────────────────────

/// Why a conversation file was not read (logged and counted, never shown
/// as zero).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError(pub String);

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Val<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

type Fields<'a> = Vec<(u32, Val<'a>)>;

fn varint(bytes: &[u8], at: &mut usize) -> Result<u64, ReadError> {
    let mut value: u64 = 0;
    for shift in (0..70).step_by(7) {
        let Some(&b) = bytes.get(*at) else { return Err(ReadError("truncated varint".into())) };
        *at += 1;
        if shift == 63 && b > 1 {
            return Err(ReadError("varint too long".into()));
        }
        value |= u64::from(b & 0x7f) << shift;
        if b < 0x80 {
            return Ok(value);
        }
    }
    Err(ReadError("varint too long".into()))
}

/// The top-level fields of one message. Wire types 0, 1, 2 and 5 are
/// understood (1 and 5 skipped); anything else is an unknown format.
fn fields(bytes: &[u8]) -> Result<Fields<'_>, ReadError> {
    let mut at = 0;
    let mut out = Vec::new();
    while at < bytes.len() {
        let tag = varint(bytes, &mut at)?;
        let number = u32::try_from(tag >> 3).map_err(|_| ReadError("field number too large".into()))?;
        if number == 0 {
            return Err(ReadError("field number 0".into()));
        }
        match tag & 7 {
            0 => out.push((number, Val::Varint(varint(bytes, &mut at)?))),
            1 | 5 => {
                let len = if tag & 7 == 1 { 8 } else { 4 };
                if len > bytes.len() - at {
                    return Err(ReadError("truncated fixed field".into()));
                }
                at += len;
            }
            2 => {
                let len = usize::try_from(varint(bytes, &mut at)?).map_err(|_| ReadError("length too large".into()))?;
                if len > bytes.len() - at {
                    return Err(ReadError("truncated field".into()));
                }
                out.push((number, Val::Bytes(&bytes[at..at + len])));
                at += len;
            }
            w => return Err(ReadError(format!("unsupported wire type {w}"))),
        }
    }
    Ok(out)
}

fn num(f: &Fields<'_>, n: u32) -> u64 {
    f.iter().find_map(|(k, v)| match v {
        Val::Varint(x) if *k == n => Some(*x),
        _ => None,
    })
    .unwrap_or(0)
}

fn bytes_at<'a>(f: &Fields<'a>, n: u32) -> Option<&'a [u8]> {
    f.iter().find_map(|(k, v)| match v {
        Val::Bytes(b) if *k == n => Some(*b),
        _ => None,
    })
}

fn all_bytes<'a>(f: &Fields<'a>, n: u32) -> Vec<&'a [u8]> {
    f.iter()
        .filter_map(|(k, v)| match v {
            Val::Bytes(b) if *k == n => Some(*b),
            _ => None,
        })
        .collect()
}

fn nested<'a>(f: &Fields<'a>, n: u32) -> Result<Fields<'a>, ReadError> {
    match bytes_at(f, n) {
        Some(b) => fields(b),
        None => Ok(Vec::new()),
    }
}

fn text(f: &Fields<'_>, n: u32) -> Result<String, ReadError> {
    match bytes_at(f, n) {
        None => Ok(String::new()),
        Some(b) => std::str::from_utf8(b).map(|s| s.trim().to_string()).map_err(|_| ReadError(format!("field {n} is not text"))),
    }
}

/// `{1: seconds, 2: nanos}` → unix ms.
fn timestamp_ms(f: &Fields<'_>) -> Option<i64> {
    let secs = i64::try_from(num(f, 1)).ok().filter(|s| *s > 0)?;
    Some(secs * 1000 + (num(f, 2) / 1_000_000) as i64)
}

fn clamp(x: u64) -> i64 {
    i64::try_from(x).unwrap_or(i64::MAX)
}

/// One usage entry (T3's field map): 1 model id, 2 uncached input,
/// 3 output, 4 cache write, 5 cache read, 9 reasoning, 10 output parts,
/// 11 / 12 / 7 ids that name the same request in several places.
#[derive(Debug, Clone, PartialEq)]
struct Usage {
    model_id: u64,
    input: i64,
    output: i64,
    cache_write: i64,
    cache_read: i64,
    reasoning: i64,
    keys: Vec<String>,
}

fn usage(bytes: &[u8]) -> Result<Usage, ReadError> {
    let f = fields(bytes)?;
    let reasoning = num(&f, 9);
    let output = num(&f, 3).max(reasoning.saturating_add(num(&f, 10)));
    let mut keys = Vec::new();
    for n in [11, 12, 7] {
        let id = text(&f, n)?;
        if !id.is_empty() {
            keys.push(format!("{n}:{id}"));
        }
    }
    Ok(Usage {
        model_id: num(&f, 1),
        input: clamp(num(&f, 2)),
        output: clamp(output),
        cache_write: clamp(num(&f, 4)),
        cache_read: clamp(num(&f, 5)),
        reasoning: clamp(reasoning.min(output)),
        keys,
    })
}

/// One generation (`gen_metadata.data`) or step (`steps.metadata`).
#[derive(Debug, Clone, PartialEq)]
struct Meta {
    model: String,
    model_id: u64,
    ts_ms: Option<i64>,
    usages: Vec<Usage>,
}

fn names_to_model(names: [String; 2]) -> String {
    let names = names.map(|n| model_name(&n));
    if let Some(n) = names.iter().find(|n| is_concrete(n)) {
        return n.clone();
    }
    names.iter().find(|n| !n.is_empty() && !n.starts_with("model_") && !n.starts_with("model-")).cloned().unwrap_or_default()
}

/// `gen_metadata.data`: `{1: {3 model id, 4 usage, 9: {4: timestamp},
/// 17 retries {2 usage}, 19 / 21 names}}`.
fn generation(blob: &[u8]) -> Result<Meta, ReadError> {
    let root = fields(blob)?;
    let Some(inner) = bytes_at(&root, 1) else { return Err(ReadError("generation without its metadata".into())) };
    let data = fields(inner)?;
    let mut usages = Vec::new();
    if let Some(u) = bytes_at(&data, 4) {
        usages.push(usage(u)?);
    }
    for retry in all_bytes(&data, 17) {
        if let Some(u) = bytes_at(&fields(retry)?, 2) {
            usages.push(usage(u)?);
        }
    }
    let model_id = match num(&data, 3) {
        0 => usages.first().map_or(0, |u| u.model_id),
        id => id,
    };
    let ts_ms = timestamp_ms(&nested(&nested(&data, 9)?, 4)?);
    Ok(Meta { model: names_to_model([text(&data, 19)?, text(&data, 21)?]), model_id, ts_ms, usages })
}

/// `steps.metadata`: `{1 / 8 timestamps, 9 usage, 24: {1 model id,
/// 8 / 12 names}, 28 retries {2 usage}}`.
fn step(blob: &[u8]) -> Result<Meta, ReadError> {
    let data = fields(blob)?;
    let model = nested(&data, 24)?;
    let mut usages = Vec::new();
    if let Some(u) = bytes_at(&data, 9) {
        usages.push(usage(u)?);
    }
    for retry in all_bytes(&data, 28) {
        if let Some(u) = bytes_at(&fields(retry)?, 2) {
            usages.push(usage(u)?);
        }
    }
    let model_id = match num(&model, 1) {
        0 => usages.first().map_or(0, |u| u.model_id),
        id => id,
    };
    let ts_ms = timestamp_ms(&nested(&data, 8)?).or(timestamp_ms(&nested(&data, 1)?));
    Ok(Meta { model: names_to_model([text(&model, 12)?, text(&model, 8)?]), model_id, ts_ms, usages })
}

// ── Model names and prices ──────────────────────────────────────────

/// Model ids seen without a name (T3's offline table, cross-checked there
/// against ccusage and agent-cost-dashboard). A name in the file wins.
const MODEL_IDS: &[(u64, &str)] = &[
    (246, "gemini-2.5-pro"),
    (312, "gemini-2.5-flash"),
    (313, "gemini-2.5-flash-thinking"),
    (329, "gemini-2.5-flash-thinking"),
    (330, "gemini-2.5-flash-lite"),
    (281, "claude-sonnet-4"),
    (282, "claude-sonnet-4"),
    (290, "claude-opus-4"),
    (291, "claude-opus-4"),
    (333, "claude-sonnet-4-5"),
    (334, "claude-sonnet-4-5"),
    (340, "claude-haiku-4-5"),
    (341, "claude-haiku-4-5"),
    (342, "gpt-oss-120b-medium"),
    (1026, "claude-opus-4-6"),
    (1035, "claude-sonnet-4-6"),
    (1016, "gemini-3.1-pro"),
    (1036, "gemini-3.1-pro"),
    (1037, "gemini-3.1-pro"),
    (1018, "gemini-3-flash-preview"),
    (1084, "gemini-3-flash-preview"),
    (1047, "gemini-3-flash-preview"),
    (1020, "gemini-3.5-flash-medium"),
    (1021, "gemini-3.1-flash-image"),
    (1050, "gemini-3.1-flash-lite"),
    (1071, "gemini-3.6-flash-high"),
    (1072, "gemini-3.6-flash-medium"),
    (1073, "gemini-3.6-flash-low"),
    (1132, "gemini-3.5-flash-high"),
    (1133, "gemini-3.5-flash-high"),
    (1187, "gemini-3.5-flash-extra-low"),
    (1196, "gemini-3.6-flash"),
    (1266, "gemini-3.6-flash"),
    (1298, "gemini-3.7-flash-high"),
    (1299, "gemini-3.7-flash-medium"),
    (1300, "gemini-3.7-flash-low"),
    (1301, "gemini-3.7-flash-tiered"),
    (1318, "gemini-3.8-flash-high"),
    (1319, "gemini-3.8-flash-medium"),
    (1320, "gemini-3.8-flash-low"),
    (1322, "gemini-3.8-flash-tiered"),
    (1402, "claude-opus-5-5"),
    (1417, "gemini-4-argon"),
    (1418, "gemini-4-argon"),
    (1419, "gemini-4-argon"),
    (1427, "gemini-4-carbon"),
    (1437, "gemini-4-carbon"),
    (1525, "gemini-4-hydrogen"),
    (1526, "gemini-4-hydrogen"),
    (1527, "gemini-4-hydrogen"),
    (1532, "gemini-4-neon"),
    (1533, "gemini-4-neon"),
    (1537, "gemini-pro-orchestrator-neon"),
    (1667, "gemini-pro-orchestrator"),
    (1669, "gemini-4-hydrogen-orchestrator"),
    (1681, "gemini-pro-orchestrator-argon"),
];

fn known_model(id: u64) -> Option<&'static str> {
    MODEL_IDS.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
}

/// A display name as agy writes it (`Claude 4.5 Sonnet (Thinking)`) in the
/// ledger's form (`claude-sonnet-4-5-thinking`).
pub fn model_name(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    if s.is_empty() {
        return s;
    }
    // A trailing "(variant)" becomes "-variant".
    if s.ends_with(')') {
        if let Some(open) = s.rfind('(') {
            let variant = s[open + 1..s.len() - 1].trim().to_string();
            s = format!("{}-{}", s[..open].trim_end(), variant);
        }
    }
    let s: String = s.split_whitespace().collect::<Vec<_>>().join("-");
    if let Some(rest) = s.strip_prefix("claude-") {
        // `claude-4.5-sonnet` → `claude-sonnet-4-5`.
        let mut parts = rest.splitn(3, '-');
        let (a, b, tail) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next());
        let is_version = !a.is_empty() && a.chars().all(|c| c.is_ascii_digit() || c == '.');
        let reordered = if is_version && matches!(b, "sonnet" | "opus" | "haiku") {
            match tail {
                Some(t) => format!("claude-{b}-{a}-{t}"),
                None => format!("claude-{b}-{a}"),
            }
        } else {
            s.clone()
        };
        return reordered.replace('.', "-");
    }
    s
}

fn is_concrete(model: &str) -> bool {
    let concrete = (model.starts_with("gemini-") && model[7..].starts_with(|c: char| c.is_ascii_digit()))
        || ["claude-sonnet-", "claude-opus-", "claude-haiku-"]
            .iter()
            .any(|p| model.strip_prefix(p).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())))
        || model.starts_with("gpt-");
    concrete && !is_gemini3_flash_alias(model)
}

/// `gemini-3-flash-agent`, `-agent-a`, `-agent-b`, `-a`, `-b`.
fn is_gemini3_flash_alias(model: &str) -> bool {
    matches!(
        model.strip_prefix("gemini-3-flash-"),
        Some("agent" | "agent-a" | "agent-b" | "a" | "b")
    )
}

/// The model a row is priced as: effort and routing variants share their
/// base model's price (T3's `antigravityRateModel`).
pub fn rate_model(model: &str) -> String {
    if is_gemini3_flash_alias(model) {
        return "gemini-3.5-flash".into();
    }
    match model {
        "gemini-3.7-flash-safety-le" => return "gemini-3.7-flash".into(),
        "gemini-pro-orchestrator-neon" => return "gemini-4-neon".into(),
        "gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro" => return "gemini-4-argon".into(),
        "gemini-pro-orchestrator" => return "gemini-4-carbon".into(),
        _ => {}
    }
    const SUFFIXES: [&str; 12] =
        ["extra-low", "low", "medium", "high", "tiered", "control", "thinking", "agent", "orchestrator", "trial", "n", "r"];
    let mut base = model.to_string();
    for s in SUFFIXES {
        if let Some(b) = model.strip_suffix(&format!("-{s}")) {
            base = b.to_string();
            break;
        }
    }
    if base == "gemini-3-flash" {
        return "gemini-3-flash-preview".into();
    }
    base
}

// ── One conversation file ───────────────────────────────────────────

/// Open a conversation file read-only: never written, never locked for
/// writing, and a writer holding it makes us give up within 100 ms.
fn open_ro(path: &Path) -> Result<Connection, ReadError> {
    let raw = path.to_string_lossy();
    let mut escaped = String::with_capacity(raw.len() + 12);
    for ch in raw.chars() {
        match ch {
            '%' => escaped.push_str("%25"),
            '?' => escaped.push_str("%3F"),
            '#' => escaped.push_str("%23"),
            _ => escaped.push(ch),
        }
    }
    let conn = Connection::open_with_flags(
        format!("file:{escaped}?mode=ro"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| ReadError(format!("open: {e}")))?;
    conn.busy_timeout(Duration::from_millis(100)).map_err(|e| ReadError(format!("busy timeout: {e}")))?;
    Ok(conn)
}

fn table_names(conn: &Connection) -> Result<Vec<String>, ReadError> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .map_err(|e| ReadError(format!("tables: {e}")))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| ReadError(format!("tables: {e}")))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| ReadError(format!("tables: {e}")))
}

/// `(idx, blob)` rows of one table, by rowid. A NULL blob is skipped.
fn blobs(conn: &Connection, sql: &str) -> Result<Vec<(i64, Vec<u8>)>, ReadError> {
    let mut stmt = conn.prepare(sql).map_err(|e| ReadError(format!("unknown layout: {e}")))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<Vec<u8>>>(1)?)))
        .map_err(|e| ReadError(format!("unknown layout: {e}")))?;
    let mut out = Vec::new();
    for row in rows {
        let (idx, blob) = row.map_err(|e| ReadError(format!("unknown layout: {e}")))?;
        if let Some(b) = blob {
            out.push((idx, b));
        }
    }
    Ok(out)
}

/// What one read transaction returns: generations and steps by `idx`, and
/// the conversation's own start time.
type Read = (Vec<(i64, Meta)>, Vec<(i64, Meta)>, Option<i64>);

/// One usage entry before duplicates are merged.
struct Candidate {
    usage: Usage,
    model: String,
    ts_ms: Option<i64>,
    fallback_key: String,
}

/// Read one conversation file into ledger rows.
///
/// - `Ok(None)`: not a conversation store (no `steps` / `gen_metadata`;
///   agy's `conversation_summaries.db` is one).
/// - `Ok(Some(rows))`: every usage entry, duplicates merged (the same id
///   in a step and its generation, or a retry, counts once; counts are the
///   max of the copies). Possibly empty: a conversation with no model call
///   yet.
/// - `Err`: the tables are there but a blob or a column is not what we
///   know. The caller skips the file and logs why.
pub fn read_conversation(path: &Path, session_id: &str, workspace: &str, fallback_ms: i64) -> Result<Option<Vec<Draft>>, ReadError> {
    let conn = open_ro(path)?;
    let tables = table_names(&conn)?;
    let has = |t: &str| tables.iter().any(|n| n == t);
    if !has("gen_metadata") && !has("steps") {
        return Ok(None);
    }
    // One read transaction: a consistent view, released at once.
    conn.execute_batch("BEGIN").map_err(|e| ReadError(format!("begin: {e}")))?;
    let read = (|| -> Result<Read, ReadError> {
        let mut gens = Vec::new();
        if has("gen_metadata") {
            for (idx, b) in blobs(&conn, "SELECT idx, data FROM gen_metadata ORDER BY rowid")? {
                gens.push((idx, generation(&b).map_err(|e| ReadError(format!("generation {idx}: {e}")))?));
            }
        }
        let mut steps = Vec::new();
        if has("steps") {
            for (idx, b) in blobs(&conn, "SELECT idx, metadata FROM steps ORDER BY rowid")? {
                steps.push((idx, step(&b).map_err(|e| ReadError(format!("step {idx}: {e}")))?));
            }
        }
        let mut traj = None;
        if has("trajectory_metadata_blob") {
            for (_, b) in blobs(&conn, "SELECT rowid, data FROM trajectory_metadata_blob ORDER BY rowid")? {
                if traj.is_none() {
                    traj = timestamp_ms(&nested(&fields(&b)?, 2)?);
                }
            }
        }
        Ok((gens, steps, traj))
    })();
    let _ = conn.execute_batch("ROLLBACK");
    let (mut gens, mut steps, traj) = read?;
    gens.sort_by_key(|(i, _)| *i);
    steps.sort_by_key(|(i, _)| *i);

    // Model ids this file names concretely.
    let mut learned: HashMap<u64, Option<String>> = HashMap::new();
    for (_, m) in gens.iter().chain(steps.iter()) {
        if m.model_id > 0 && is_concrete(&m.model) {
            match learned.get(&m.model_id) {
                None => {
                    learned.insert(m.model_id, Some(m.model.clone()));
                }
                Some(Some(prev)) if rate_model(prev) != rate_model(&m.model) => {
                    learned.insert(m.model_id, None);
                }
                _ => {}
            }
        }
    }

    let gen_by_idx: HashMap<i64, &Meta> = gens.iter().map(|(i, m)| (*i, m)).collect();
    let mut cands: Vec<Candidate> = Vec::new();
    for (source, entries) in [("step", &steps), ("generation", &gens)] {
        for (pos, (idx, meta)) in entries.iter().enumerate() {
            for (ui, u) in meta.usages.iter().enumerate() {
                if u.input + u.output + u.cache_read + u.cache_write == 0 {
                    continue;
                }
                let model_id = if u.model_id > 0 { u.model_id } else { meta.model_id };
                let matches = |m: &Meta| model_id == 0 || m.model_id == model_id;
                let gen = if source == "step" { gen_by_idx.get(idx).copied() } else { None };
                let named = if matches(meta) && !meta.model.is_empty() {
                    meta.model.clone()
                } else if let Some(g) = gen.filter(|g| matches(g)) {
                    g.model.clone()
                } else {
                    String::new()
                };
                let model = if is_concrete(&named) {
                    named
                } else if let Some(Some(l)) = learned.get(&model_id) {
                    l.clone()
                } else if let Some(k) = known_model(model_id).filter(|_| learned.get(&model_id) != Some(&None)) {
                    k.to_string()
                } else if !named.is_empty() {
                    named
                } else if model_id > 0 {
                    format!("antigravity-model-{model_id}")
                } else {
                    "antigravity-unknown".to_string()
                };
                cands.push(Candidate {
                    usage: u.clone(),
                    model,
                    ts_ms: meta.ts_ms,
                    fallback_key: format!("{session_id}:{source}:{pos}:{ui}"),
                });
            }
        }
    }

    // Merge copies that share any id (union-find, the first one owns).
    let mut parent: Vec<usize> = (0..cands.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for (i, c) in cands.iter().enumerate() {
        for k in &c.usage.keys {
            if let Some(&j) = seen.get(k.as_str()) {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                if a != b {
                    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                    parent[hi] = lo;
                }
            } else {
                seen.insert(k.as_str(), i);
            }
        }
    }
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut slot: HashMap<usize, usize> = HashMap::new();
    for i in 0..cands.len() {
        let r = find(&mut parent, i);
        match slot.get(&r) {
            Some(&g) => groups[g].1.push(i),
            None => {
                slot.insert(r, groups.len());
                groups.push((r, vec![i]));
            }
        }
    }

    let mut out = Vec::new();
    for (owner, members) in groups {
        let first = &cands[owner];
        let mut d = Draft {
            turn_key: format!("agy:{}", first.usage.keys.first().cloned().unwrap_or_else(|| first.fallback_key.clone())),
            workspace: workspace.to_string(),
            model: first.model.clone(),
            session_id: session_id.to_string(),
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            reasoning: 0,
            recorded_at: String::new(),
            recorded_ms: None,
            provider_cost_usd: None,
        };
        let mut best_ts: Option<i64> = None;
        for &m in &members {
            let c = &cands[m];
            d.input = d.input.max(c.usage.input);
            d.output = d.output.max(c.usage.output);
            d.cache_read = d.cache_read.max(c.usage.cache_read);
            d.cache_write = d.cache_write.max(c.usage.cache_write);
            d.reasoning = d.reasoning.max(c.usage.reasoning);
            if !is_concrete(&d.model) && is_concrete(&c.model) {
                d.model = c.model.clone();
            }
            if let Some(t) = c.ts_ms {
                best_ts = Some(best_ts.map_or(t, |b| b.min(t)));
            }
        }
        let ms = best_ts.or(traj).unwrap_or(fallback_ms);
        d.recorded_ms = (ms > 0).then_some(ms);
        d.recorded_at = chrono::DateTime::from_timestamp_millis(ms)
            .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .unwrap_or_default();
        out.push(d);
    }
    Ok(Some(out))
}

#[cfg(test)]
#[path = "agy_tests.rs"]
mod tests;
