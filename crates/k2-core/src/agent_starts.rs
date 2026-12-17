//! The record of agent starts: `<K2 home>/agent-starts.jsonl`, one JSON
//! object per line in the Access Audit's shape ([`crate::auth_audit`]), read
//! by the same route and viewer.
//!
//! A file of its own, so a busy server's starts never push sign-ins and
//! permission answers out of the audit log. Repeats fold: a start whose
//! `detail` is the one of a line already there (the session and times
//! aside), with nothing changed, adds to that line's `count` and moves its
//! `last`. A start where something changed always gets its own line.
//! Kept: [`KEEP_DAYS`] days, at most [`MAX_BYTES`]; past that, unchanged
//! lines go before changed ones, from the agent with the most lines first.
//!
//! No secrets: names of variables, never values, and no arguments.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};

pub const EVENT: &str = "agent-start";
pub const KEEP_DAYS: i64 = 30;
pub const MAX_BYTES: usize = 1024 * 1024;

static LOCK: Mutex<()> = Mutex::new(());

/// One start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Start {
    /// The agent, by its handle, and its workspace id.
    pub agent: String,
    pub workspace_id: String,
    /// `main`, `sidecar`, `heartbeat <name>`, `terminal`, `api`.
    pub lane: String,
    pub session_id: String,
    /// Who or what started it: `owner`, `login:<name>`, `agent:<handle>`,
    /// `heartbeat:<name>`, `server`.
    pub started_by: String,
    /// The session that asked, when an agent did.
    pub asked_by_session: Option<String>,
    /// Where the command came from: `role file`, `preset`, `saved tab`,
    /// `request`.
    pub source: String,
    pub program: String,
    /// Names a role file or preset set.
    pub env_names: Vec<String>,
    /// Names left out of the start.
    pub left_out: Vec<String>,
    /// The role file's launch block isn't the one of the main session's last
    /// start.
    pub block_changed: bool,
    /// The session that last saved the role file through K2, when known.
    pub block_changed_by: Option<String>,
    /// A changed block wasn't used yet.
    pub held_back: bool,
}

impl Start {
    /// What two starts share to fold into one line.
    fn same(&self) -> Value {
        json!({
            "workspace": self.workspace_id,
            "lane": self.lane,
            "startedBy": self.started_by,
            "source": self.source,
            "program": self.program,
            "envNames": self.env_names,
            "leftOut": self.left_out,
        })
    }

    fn changed(&self) -> bool {
        self.block_changed || self.held_back
    }

    fn line(&self, now: &str) -> Value {
        let mut detail = json!({ "same": self.same(), "session": self.session_id, "count": 1, "first": now, "last": now });
        if let Some(s) = &self.asked_by_session {
            detail["askedBySession"] = json!(s);
        }
        if self.changed() {
            detail["launchBlockChanged"] = json!(true);
            detail["launchBlockHeldBack"] = json!(self.held_back);
            detail["launchBlockChangedBy"] = json!(self.block_changed_by);
        }
        let mut v = json!({
            "ts": now, "event": EVENT, "user": format!("agent:{}", self.agent),
            "outcome": "", "ingress": "-", "ip": "-", "client": "daemon", "actor": self.started_by, "detail": detail,
        });
        v["outcome"] = json!(words(&v["detail"]));
        v
    }
}

/// The line's one sentence, for the viewer.
fn words(d: &Value) -> String {
    let s = &d["same"];
    let text = |k: &str| s[k].as_str().unwrap_or("-").to_string();
    let list = |k: &str| s[k].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let mut out = format!("started {} ({}) from {}, by {}", text("program"), text("lane"), text("source"), text("startedBy"));
    if !list("envNames").is_empty() {
        out.push_str(&format!("; sets {}", list("envNames")));
    }
    if !list("leftOut").is_empty() {
        out.push_str(&format!("; left out {}", list("leftOut")));
    }
    if d["launchBlockChanged"] == json!(true) {
        out.push_str("; its launch block changed");
        if let Some(by) = d["launchBlockChangedBy"].as_str() {
            out.push_str(&format!(" (saved by session {by})"));
        }
        if d["launchBlockHeldBack"] == json!(true) {
            out.push_str(", started with the one before");
        }
    }
    if let Some(n) = d["count"].as_u64().filter(|n| *n > 1) {
        out.push_str(&format!("; {n} times since {}", d["first"].as_str().unwrap_or("-")));
    }
    out
}

fn is_changed(v: &Value) -> bool {
    v["detail"]["launchBlockChanged"] == json!(true)
}

/// Add `start` to `lines` (oldest first): folded into a repeat, or its own
/// line; then drop what is too old or too much.
pub fn add(lines: &mut Vec<Value>, start: &Start, now: chrono::DateTime<chrono::Utc>, max_bytes: usize) {
    let stamp = |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (ts, same) = (stamp(now), start.same());
    let repeat = (!start.changed()).then(|| lines.iter().rposition(|l| !is_changed(l) && l["detail"]["same"] == same)).flatten();
    match repeat {
        Some(i) => {
            let mut l = lines.remove(i);
            l["ts"] = json!(ts);
            l["detail"]["last"] = json!(ts);
            l["detail"]["session"] = json!(start.session_id);
            l["detail"]["count"] = json!(l["detail"]["count"].as_u64().unwrap_or(1) + 1);
            if let Some(d) = l["detail"].as_object_mut() {
                match &start.asked_by_session {
                    Some(s) => d.insert("askedBySession".into(), json!(s)),
                    None => d.remove("askedBySession"),
                };
            }
            l["outcome"] = json!(words(&l["detail"]));
            lines.push(l);
        }
        None => lines.push(start.line(&ts)),
    }
    let oldest = stamp(now - chrono::Duration::days(KEEP_DAYS));
    lines.retain(|l| l["ts"].as_str().is_some_and(|t| t >= oldest.as_str()));
    let mut size: usize = lines.iter().map(|l| l.to_string().len() + 1).sum();
    while size > max_bytes && lines.len() > 1 {
        let Some(i) = first_to_go(lines) else { break };
        size -= lines.remove(i).to_string().len() + 1;
    }
}

/// The line to drop first: the oldest unchanged one of the agent with the
/// most unchanged lines, else the oldest changed one of the agent with the
/// most lines. Never the newest line.
fn first_to_go(lines: &[Value]) -> Option<usize> {
    let older = &lines[..lines.len() - 1];
    for changed in [false, true] {
        let of = |l: &Value| l["detail"]["same"]["workspace"].as_str().unwrap_or("").to_string();
        let mut count: std::collections::BTreeMap<String, usize> = Default::default();
        for l in older.iter().filter(|l| is_changed(l) == changed) {
            *count.entry(of(l)).or_default() += 1;
        }
        if let Some((ws, _)) = count.into_iter().max_by_key(|(_, n)| *n) {
            return older.iter().position(|l| is_changed(l) == changed && of(l) == ws);
        }
    }
    None
}

pub fn path() -> PathBuf {
    crate::paths::k2_home().join("agent-starts.jsonl")
}

fn read_lines() -> Vec<Value> {
    match std::fs::read_to_string(path()) {
        Ok(raw) => raw.lines().filter_map(|l| serde_json::from_str(l).ok()).collect(),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                crate::log_debug!("[agent-starts] WARN can't read {}: {e}", path().display());
            }
            Vec::new()
        }
    }
}

/// Every line kept, oldest first.
pub fn read_all() -> Vec<Value> {
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    read_lines()
}

/// Record one start. Best effort: a failure is logged, the agent runs.
pub fn record(start: &Start) {
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut lines = read_lines();
    add(&mut lines, start, chrono::Utc::now(), MAX_BYTES);
    let body: String = lines.iter().map(|l| l.to_string() + "\n").collect();
    if let Err(e) = crate::fs_atomic::atomic_write_private(&path(), body.as_bytes()) {
        crate::log_debug!("[agent-starts] WARN not written: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minute: i64) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2030-01-01T00:00:00Z").unwrap().to_utc() + chrono::Duration::minutes(minute)
    }

    fn start(ws: &str, session: &str) -> Start {
        Start {
            agent: "bot".into(),
            workspace_id: ws.into(),
            lane: "heartbeat daily".into(),
            session_id: session.into(),
            started_by: "heartbeat:daily".into(),
            source: "preset".into(),
            program: "claude".into(),
            env_names: vec!["A".into()],
            ..Default::default()
        }
    }

    #[test]
    fn repeats_fold_into_one_line_with_a_count_and_times() {
        let mut lines = Vec::new();
        for i in 0..3 {
            add(&mut lines, &start("w", &format!("s{i}")), at(i), MAX_BYTES);
        }
        add(&mut lines, &Start { env_names: vec!["B".into()], ..start("w", "s3") }, at(3), MAX_BYTES);
        assert_eq!(lines.len(), 2);
        let d = &lines[0]["detail"];
        assert_eq!((d["count"].as_u64(), d["session"].as_str()), (Some(3), Some("s2")));
        assert_eq!((d["first"].as_str(), d["last"].as_str()), (Some("2030-01-01T00:00:00.000Z"), Some("2030-01-01T00:02:00.000Z")));
        assert_eq!(lines[0]["ts"], d["last"]);
        assert_eq!(lines[0]["outcome"], "started claude (heartbeat daily) from preset, by heartbeat:daily; sets A; 3 times since 2030-01-01T00:00:00.000Z");
        assert_eq!(lines[0]["user"], "agent:bot");
    }

    #[test]
    fn a_start_where_the_block_changed_has_its_own_line() {
        let mut lines = Vec::new();
        let changed = Start { block_changed: true, block_changed_by: Some("s9".into()), ..start("w", "s") };
        for (i, s) in [start("w", "a"), changed.clone(), changed.clone(), start("w", "b")].iter().enumerate() {
            add(&mut lines, s, at(i as i64), MAX_BYTES);
        }
        assert_eq!(lines.len(), 3);
        assert_eq!(lines.iter().filter(|l| is_changed(l)).count(), 2);
        assert!(lines[0]["outcome"].as_str().unwrap().ends_with("its launch block changed (saved by session s9)"), "{}", lines[0]);
        assert_eq!(lines[2]["detail"]["count"], 2);
    }

    /// One agent's many different starts make room among themselves: another
    /// agent's lines and the changed ones stay.
    #[test]
    fn many_starts_push_out_neither_changed_lines_nor_another_agents() {
        let mut lines = Vec::new();
        add(&mut lines, &start("quiet", "q"), at(0), 8_000);
        add(&mut lines, &Start { block_changed: true, ..start("busy", "c") }, at(1), 8_000);
        for i in 0..200 {
            add(&mut lines, &Start { program: format!("p{i}"), ..start("busy", "b") }, at(2 + i), 8_000);
        }
        assert!(lines.iter().map(|l| l.to_string().len() + 1).sum::<usize>() <= 8_000);
        assert!(lines.iter().any(|l| l["detail"]["same"]["workspace"] == "quiet"));
        assert!(lines.iter().any(is_changed));
        assert_eq!(lines.last().unwrap()["detail"]["same"]["program"], "p199");
    }

    #[test]
    fn a_line_goes_after_thirty_days_without_its_start() {
        let mut lines = Vec::new();
        add(&mut lines, &start("w", "old"), at(0), MAX_BYTES);
        add(&mut lines, &start("x", "kept"), at(60), MAX_BYTES);
        add(&mut lines, &start("y", "now"), at(KEEP_DAYS * 24 * 60 + 30), MAX_BYTES);
        let ws: Vec<_> = lines.iter().map(|l| l["detail"]["same"]["workspace"].clone()).collect();
        assert_eq!(ws, ["x", "y"]);
    }

    #[test]
    fn the_access_audit_shows_both_files_in_time_order() {
        let _home = crate::test_env::TempHome::new();
        crate::auth_audit::record(&crate::auth_audit::AuditEvent::new("preset-change", "owner", "ok", "-", "-", "daemon"));
        std::thread::sleep(std::time::Duration::from_millis(5));
        record(&start("w", "s"));
        std::thread::sleep(std::time::Duration::from_millis(5));
        crate::auth_audit::record(&crate::auth_audit::AuditEvent::new("logout", "owner", "ok", "-", "-", "daemon"));
        let events = |n| crate::auth_audit::tail(n).unwrap().iter().map(|e| e["event"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(events(10), ["preset-change", EVENT, "logout"]);
        assert_eq!(events(2), [EVENT, "logout"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
