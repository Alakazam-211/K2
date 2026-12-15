//! From a rollout one of Codex's own subagents wrote to the conversation
//! that started it, with bounded disk work.
//!
//! A Codex agent's own subagents write rollouts beside its own
//! (`chat_history::codex_payload_is_subagent`). A tab a follower before
//! 0.47.6 moved onto one is brought back to the conversation that started
//! it: on the passport re-check of that conversation's call, and when the
//! tab is launched again.
//!
//! Never a walk of the whole `sessions/` tree. Codex names a rollout
//! `rollout-<local time>-<thread id>[_<rollout id>].jsonl` in the
//! `sessions/YYYY/MM/DD` folder of the local day it began, and a thread id
//! is a UUIDv7 whose first 48 bits are that time in ms. A lookup by id
//! lists only that id's day folders (its local and UTC dates, a minute
//! either side) in each Codex home, and reads line 1 of the file named for
//! it, at most [`MAX_HEADER_BYTES`]. An id that is not a UUIDv7 is never
//! looked up.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

/// The most of a rollout's line 1 read (it carries Codex's base
/// instructions, tens of KB). A longer line is not read as a header.
pub const MAX_HEADER_BYTES: u64 = 512 * 1024;

// Per-thread counters (tests prove the lookups stay bounded).
thread_local! {
    static DIR_READS: Cell<usize> = const { Cell::new(0) };
    static HEADER_READS: Cell<usize> = const { Cell::new(0) };
}

/// Day folders this thread listed so far (tests).
pub fn dir_reads() -> usize {
    DIR_READS.with(|c| c.get())
}

/// Rollout headers this thread read so far (tests).
pub fn header_reads() -> usize {
    HEADER_READS.with(|c| c.get())
}

/// The start time (unix ms) of a Codex thread id: a UUIDv7 in its
/// canonical 8-4-4-4-12 lowercase or uppercase hex form. `None` for
/// anything else.
pub fn thread_id_ms(id: &str) -> Option<i64> {
    let b = id.as_bytes();
    if b.len() != 36 {
        return None;
    }
    for (i, c) in b.iter().enumerate() {
        let ok = match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        };
        if !ok {
            return None;
        }
    }
    if b[14] != b'7' {
        return None;
    }
    let hex: String = id[..8].chars().chain(id[9..13].chars()).collect();
    i64::from_str_radix(&hex, 16).ok()
}

/// The day folders a rollout begun at `ms` can be in under `root`: Codex
/// names the folder by the local day where it ran, which can be the UTC
/// day before or after (another time zone, or just past midnight). The
/// UTC day, the days either side, and this machine's local day.
fn day_dirs(root: &Path, ms: i64) -> Vec<PathBuf> {
    use chrono::{Local, TimeZone, Utc};
    let Some(utc) = Utc.timestamp_millis_opt(ms).single() else { return Vec::new() };
    let day = utc.date_naive();
    let mut days: Vec<chrono::NaiveDate> = [day.pred_opt(), Some(day), day.succ_opt()].into_iter().flatten().collect();
    let local = utc.with_timezone(&Local).date_naive();
    if !days.contains(&local) {
        days.push(local);
    }
    days.into_iter()
        .map(|d| root.join(d.format("%Y").to_string()).join(d.format("%m").to_string()).join(d.format("%d").to_string()))
        .collect()
}

/// `name` is the file Codex writes for thread `id`.
fn names_thread(name: &str, id: &str) -> bool {
    let Some(core) = name.strip_prefix("rollout-").and_then(|n| n.strip_suffix(".jsonl")) else {
        return false;
    };
    if core.get(19..20) != Some("-") {
        return false;
    }
    match core.get(20..) {
        Some(ids) => ids == id || ids.strip_prefix(id).is_some_and(|rest| rest.starts_with('_')),
        None => false,
    }
}

/// Line 1's `payload` when it is a `session_meta` record that fits in
/// [`MAX_HEADER_BYTES`].
pub fn header_payload(path: &Path) -> Option<Value> {
    HEADER_READS.with(|c| c.set(c.get() + 1));
    let file = File::open(path).ok()?;
    let mut line = String::new();
    BufReader::new(file.take(MAX_HEADER_BYTES)).read_line(&mut line).ok()?;
    if !line.ends_with('\n') && line.len() as u64 >= MAX_HEADER_BYTES {
        return None;
    }
    let header: Value = serde_json::from_str(line.trim()).ok()?;
    if header.get("type").and_then(|v| v.as_str()) != Some("session_meta") {
        return None;
    }
    header.get("payload").cloned()
}

/// A rollout header's cwd is the tab's own folder: the exact match tab
/// adoption uses (`chat_history::same_cwd`), never the project family. No
/// folder matches nothing.
fn cwd_matches(header_cwd: &str, cwd: &str) -> bool {
    let cwd = cwd.trim_end_matches('/');
    !cwd.is_empty() && !header_cwd.is_empty() && crate::chat_history::same_cwd(header_cwd, cwd)
}

/// Thread `id`'s rollout for `cwd` and its header, found by name in the
/// id's day folders.
pub fn rollout_by_id(id: &str, cwd: &str) -> Option<(PathBuf, Value)> {
    let ms = thread_id_ms(id)?;
    for root in crate::session_homes::roots(crate::llm_accounts::Tool::Codex, "sessions") {
        for dir in day_dirs(&root, ms) {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            DIR_READS.with(|c| c.set(c.get() + 1));
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !names_thread(&name.to_string_lossy(), id) {
                    continue;
                }
                let path = entry.path();
                let Some(payload) = header_payload(&path) else { continue };
                if payload.get("id").and_then(|v| v.as_str()) != Some(id) {
                    continue;
                }
                let header_cwd = payload.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
                if cwd_matches(header_cwd, cwd) {
                    return Some((path, payload));
                }
            }
        }
    }
    None
}

/// The conversation a subagent's rollout leads back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub id: String,
    pub path: PathBuf,
}

/// How many subagent levels a lookup follows back: a subagent a subagent
/// spawned names its own parent, not the conversation at the top.
pub const MAX_DEPTH: usize = 8;

/// The conversation at the top of the subagent whose header is `payload`:
/// each parent named by a Codex thread id, found in the tab's own folder,
/// until one that is not a subagent. `None` for a missing or malformed
/// parent, a loop, or more than [`MAX_DEPTH`] levels.
fn root_of_payload(payload: &Value, cwd: &str) -> Option<Root> {
    let mut seen: Vec<String> = payload.get("id").and_then(|v| v.as_str()).map(str::to_string).into_iter().collect();
    let mut parent = crate::chat_history::codex_subagent_parent(payload)?;
    for _ in 0..MAX_DEPTH {
        if seen.contains(&parent) {
            return None;
        }
        thread_id_ms(&parent)?;
        let (path, header) = rollout_by_id(&parent, cwd)?;
        if !crate::chat_history::codex_payload_is_subagent(&header) {
            return Some(Root { id: parent, path });
        }
        parent = crate::chat_history::codex_subagent_parent(&header)?;
        seen.push(header.get("id").and_then(|v| v.as_str())?.to_string());
    }
    None
}

/// When the rollout at `path` is a subagent's in the tab's folder `cwd`,
/// the conversation at its top.
pub fn root_of_rollout(path: &Path, cwd: &str) -> Option<Root> {
    let payload = header_payload(path)?;
    let header_cwd = payload.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
    if !cwd_matches(header_cwd, cwd) {
        return None;
    }
    root_of_payload(&payload, cwd)
}

/// Each (id, folder)'s answer from [`root_of_id`].
type Memo = Mutex<HashMap<(String, String), Option<Root>>>;

fn memo() -> &'static Memo {
    static M: OnceLock<Memo> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

const MEMO_CAP: usize = 1024;

/// When thread `id` (a tab's saved conversation) is a subagent's, the
/// conversation it leads back to. A sure answer is kept per id and folder
/// (a rollout's line 1 never changes), so a later launch of the same tab
/// does no disk work at all. No folder: `None`, with no lookup.
pub fn root_of_id(id: &str, cwd: &str) -> Option<Root> {
    let cwd = cwd.trim_end_matches('/');
    if cwd.is_empty() {
        return None;
    }
    thread_id_ms(id)?;
    let key = (id.to_string(), cwd.to_string());
    if let Some(known) = memo().lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return known.clone();
    }
    // Kept: a root found, or a header read and parsed that is not a
    // subagent's. Never "not found" (not written yet, mid-write,
    // unreadable) or a chain that broke: the next launch asks again.
    let (found, keep) = match rollout_by_id(id, cwd) {
        None => (None, false),
        Some((_, payload)) if !crate::chat_history::codex_payload_is_subagent(&payload) => (None, true),
        Some((_, payload)) => {
            let root = root_of_payload(&payload, cwd);
            let keep = root.is_some();
            (root, keep)
        }
    };
    if keep {
        let mut m = memo().lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= MEMO_CAP {
            m.clear();
        }
        m.insert(key, found.clone());
    }
    found
}

/// Codex rollouts as Codex writes them, for tests here and in the daemon.
#[doc(hidden)]
pub mod fixtures {
    use std::path::{Path, PathBuf};

    /// A UUIDv7 Codex thread id begun at `ms` (`n` keeps ids apart).
    pub fn thread_id(ms: i64, n: u64) -> String {
        let t = format!("{:012x}", ms);
        format!("{}-{}-7{:03x}-8{:03x}-{:012x}", &t[..8], &t[8..12], n & 0xfff, (n >> 12) & 0xfff, n)
    }

    /// Write thread `id`'s rollout under `sessions` (`<home>/.codex/sessions`)
    /// with Codex's own folder and name for the id's start time: line 1 is
    /// its `session_meta` with `cwd` and `source` (codex-rs
    /// `SessionSource`).
    pub fn write_rollout(sessions: &Path, id: &str, cwd: &str, source: serde_json::Value) -> PathBuf {
        let ms = super::thread_id_ms(id).expect("a UUIDv7 thread id");
        let utc = chrono::DateTime::from_timestamp_millis(ms).expect("time");
        let local = utc.with_timezone(&chrono::Local);
        let dir = sessions.join(local.format("%Y/%m/%d").to_string());
        std::fs::create_dir_all(&dir).expect("codex day dir");
        let path = dir.join(format!("rollout-{}-{id}.jsonl", local.format("%Y-%m-%dT%H-%M-%S")));
        let ts = utc.to_rfc3339();
        let header = serde_json::json!({
            "timestamp": ts,
            "type": "session_meta",
            "payload": {"id": id, "timestamp": ts, "cwd": cwd, "originator": "codex_cli_rs", "source": source}
        });
        std::fs::write(&path, format!("{header}\n")).expect("write rollout");
        path
    }

    /// Forget every id's answer ([`super::root_of_id`] keeps them).
    pub fn forget() {
        super::memo().lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// The `source` of a subagent `parent` spawned.
    pub fn spawned_by(parent: &str) -> serde_json::Value {
        serde_json::json!({"subagent": {"thread_spawn": {"parent_thread_id": parent, "depth": 1}}})
    }
}

#[cfg(test)]
#[path = "codex_subagent_tests.rs"]
mod tests;
