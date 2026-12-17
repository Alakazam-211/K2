//! Append-only auth audit log — `~/.k2/auth-audit.jsonl`.
//!
//! PRD `prd-connect-login-edge-only-v1.md` §5. One JSON object per line:
//!
//! ```json
//! {"ts":"<RFC3339>","event":"login","user":"<as submitted, trimmed, ≤64>",
//!  "outcome":"ok|bad_creds|locked|blocked_ingress|bad_attest:<reason>|rate_limited",
//!  "ingress":"loopback|lan|tunnel|edge:<kid>","ip":"<ip or ->","client":"web|api"}
//! ```
//!
//! Also `change-password`, `logout` and `set-password` events. The file is
//! 0600, appended under a process-wide lock, and rotated at
//! [`ROTATE_BYTES`] to `auth-audit.jsonl.1` (one generation kept, L2).
//! `tail(n)` reads the previous generation first so a fresh rotation does
//! not blank the view.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// L2 — rotate once the live file reaches this size.
pub const ROTATE_BYTES: u64 = 5 * 1024 * 1024;
/// L3 — `GET /cli/users/audit?tail=N` defaults / bounds.
pub const DEFAULT_TAIL: usize = 50;
pub const MAX_TAIL: usize = 1000;
/// L1 — the submitted username is truncated to this many chars.
pub const MAX_USER_CHARS: usize = 64;

/// One audit record (all strings; the writer owns the timestamp).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    /// `login` | `change-password` | `logout` | `set-password` | `add-user` (and others).
    pub event: String,
    pub user: String,
    pub outcome: String,
    /// `loopback` | `lan` | `tunnel` | `edge:<kid>`.
    pub ingress: String,
    /// Client IP when known, else `-`.
    pub ip: String,
    /// `web` | `api`.
    pub client: String,
    /// Who acted when that is not `user` (phone-web-off F2: the minting
    /// actor of a pairing code, `owner-token` or `user:<name>`). Written
    /// only when set.
    pub actor: Option<String>,
}

impl AuditEvent {
    pub fn new(
        event: &str,
        user: &str,
        outcome: impl Into<String>,
        ingress: impl Into<String>,
        ip: impl Into<String>,
        client: &str,
    ) -> Self {
        Self {
            event: event.to_string(),
            user: typed_user(event, user),
            outcome: outcome.into(),
            ingress: ingress.into(),
            ip: ip.into(),
            client: client.to_string(),
            actor: None,
        }
    }

    /// The same record naming who acted (see [`AuditEvent::actor`]).
    pub fn with_actor(mut self, actor: &str) -> Self {
        self.actor = Some(clean_user(actor));
        self
    }
}

/// Events whose `user` is the name someone typed at a sign-in, not one
/// the server resolved (a session, a pairing code, the owner).
pub const TYPED_USER_EVENTS: &[&str] = &["login", "device-password-ticket"];

/// What a typed-name event records as `user` when the name matches no
/// login (0.46.20): a password pasted into the username box must never
/// land in the audit log. The one spelling: the compliance collector
/// (`compliance::collectors::access::UNKNOWN_USERNAME`) reads the same
/// value, and no login may take the name
/// (`connect_users::RESERVED_USERNAMES`).
pub const UNKNOWN_USERNAME: &str = "unknown_username";

/// [`clean_user`], except that for a [`TYPED_USER_EVENTS`] event a name
/// that matches no Connect login is [`UNKNOWN_USERNAME`] (an empty name, a
/// body with none, stays empty). A real login keeps the name as typed.
fn typed_user(event: &str, raw: &str) -> String {
    let user = clean_user(raw);
    if user.is_empty() || !TYPED_USER_EVENTS.contains(&event) {
        return user;
    }
    match crate::connect_users::role_for_user(&user) {
        Some(_) => user,
        None => UNKNOWN_USERNAME.to_string(),
    }
}

/// Trim + cap the submitted username (never store unbounded attacker input).
pub fn clean_user(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out: String = trimmed.chars().take(MAX_USER_CHARS).collect();
    // Keep the line single-line JSON-safe even before serde escaping.
    out.retain(|c| !c.is_control());
    out
}

fn config_dir() -> PathBuf {
    crate::paths::k2_home()
}

/// `~/.k2/auth-audit.jsonl`
pub fn path() -> PathBuf {
    config_dir().join("auth-audit.jsonl")
}

/// `~/.k2/auth-audit.jsonl.1` (the single rotated generation).
pub fn rotated_path() -> PathBuf {
    config_dir().join("auth-audit.jsonl.1")
}

fn write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[cfg(unix)]
fn restrict_mode(file: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)) {
        crate::log_debug!("[auth_audit] WARN chmod 0600 {}: {e}", file.display());
    }
}

/// Windows: an owner-only DACL, the 0600 of this OS.
#[cfg(not(unix))]
fn restrict_mode(file: &std::path::Path) {
    if let Err(e) = crate::private_fs::make_private_file(file) {
        crate::log_debug!("[auth_audit] WARN make owner-only {}: {e}", file.display());
    }
}

fn render_line(ev: &AuditEvent) -> String {
    let mut v = serde_json::json!({
        "ts": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "event": ev.event,
        "user": ev.user,
        "outcome": ev.outcome,
        "ingress": ev.ingress,
        "ip": ev.ip,
        "client": ev.client,
    });
    if let Some(actor) = &ev.actor {
        v["actor"] = serde_json::Value::String(actor.clone());
    }
    v.to_string()
}

/// Run `f` on both files (`[rotated, live]`) under the writer's lock, so
/// no line is appended while `f` rewrites them (the 0.46.20 scrub,
/// [`crate::auth_audit_scrub`]).
pub fn with_files_locked<R>(f: impl FnOnce(&[PathBuf]) -> Result<R, String>) -> Result<R, String> {
    let _g = write_lock().lock().unwrap_or_else(|p| p.into_inner());
    f(&[rotated_path(), path()])
}

/// Append one record. Never panics; a write failure is logged (the auth
/// decision has already been made — the audit trail is best-effort but
/// loud in the daemon log when it cannot be written).
pub fn record(ev: &AuditEvent) {
    if let Err(e) = try_record(ev) {
        crate::log_debug!("[auth_audit] WARN could not append audit record: {e}");
    }
}

/// [`record`] with the error surfaced (tests assert on it).
pub fn try_record(ev: &AuditEvent) -> Result<(), String> {
    append_line(render_line(ev))
}

/// [`try_record`] plus a structured `detail` object on the same line
/// (for events whose facts do not fit the login-shaped fields, such as
/// a hosted-mail filter script K2 removed). `detail` must never carry a
/// secret.
pub fn try_record_detail(ev: &AuditEvent, detail: serde_json::Value) -> Result<(), String> {
    let mut v: serde_json::Value =
        serde_json::from_str(&render_line(ev)).map_err(|e| format!("render audit line: {e}"))?;
    v["detail"] = detail;
    append_line(v.to_string())
}

fn append_line(mut line: String) -> Result<(), String> {
    let _g = write_lock().lock().unwrap_or_else(|p| p.into_inner());
    let dir = config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let file = path();
    // L2 rotation: size check BEFORE the append so the live file never
    // exceeds the cap by more than one line.
    if let Ok(meta) = std::fs::metadata(&file) {
        if meta.len() >= ROTATE_BYTES {
            let rotated = rotated_path();
            std::fs::rename(&file, &rotated)
                .map_err(|e| format!("rotate {} → {}: {e}", file.display(), rotated.display()))?;
        }
    }
    let created = !file.exists();
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .map_err(|e| format!("open {}: {e}", file.display()))?;
    if created {
        restrict_mode(&file);
    }
    line.push('\n');
    f.write_all(line.as_bytes())
        .map_err(|e| format!("append {}: {e}", file.display()))?;
    Ok(())
}

/// Clamp a requested tail size into `1..=MAX_TAIL` (`None` → default).
pub fn clamp_tail(requested: Option<usize>) -> usize {
    requested.unwrap_or(DEFAULT_TAIL).clamp(1, MAX_TAIL)
}

/// The last `n` records (oldest first), the agent starts
/// ([`crate::agent_starts`]) among them by time, spanning the rotated
/// generation when the live file is shorter than `n`. Lines that fail to parse as
/// JSON are skipped (a torn last line during rotation) — never fatal.
pub fn tail(n: usize) -> Result<Vec<serde_json::Value>, String> {
    let n = n.clamp(1, MAX_TAIL);
    let _g = write_lock().lock().unwrap_or_else(|p| p.into_inner());
    let mut lines: Vec<String> = Vec::new();
    for file in [rotated_path(), path()] {
        if !file.exists() {
            continue;
        }
        let raw = std::fs::read_to_string(&file)
            .map_err(|e| format!("read {}: {e}", file.display()))?;
        lines.extend(raw.lines().filter(|l| !l.trim().is_empty()).map(str::to_string));
    }
    let start = lines.len().saturating_sub(n);
    let mut out: Vec<serde_json::Value> = lines[start..].iter().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).collect();
    let starts = crate::agent_starts::read_all();
    if !starts.is_empty() {
        out.extend(starts);
        out.sort_by(|a, b| a["ts"].as_str().unwrap_or("").cmp(b["ts"].as_str().unwrap_or("")));
        out.drain(..out.len().saturating_sub(n));
    }
    Ok(out)
}

/// Every record still on disk (the rotated generation first, then the live
/// file), oldest first, with no tail cap. Lines that fail to parse are
/// skipped, as in [`tail`]. For one-off passes that must see everything the
/// log still holds (the Garden access G4 pass); never on a request path.
pub fn read_all() -> Result<Vec<serde_json::Value>, String> {
    let _g = write_lock().lock().unwrap_or_else(|p| p.into_inner());
    let mut out = Vec::new();
    for file in [rotated_path(), path()] {
        let raw = match std::fs::read_to_string(&file) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("read {}: {e}", file.display())),
        };
        out.extend(
            raw.lines()
                .filter(|l| !l.trim().is_empty())
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()),
        );
    }
    Ok(out)
}

/// Whether the log (either generation) shows a login was ever used here:
/// a line with outcome `ok` naming a user other than the owner token
/// (`login`, `add-user`, `set-password`, `change-password`, `logout`, …).
/// A failed attempt never counts (its name is whatever was typed). Reads
/// line by line and stops at the first; no lock is taken (a torn line is
/// skipped). A log that can't be read counts as showing one (the caller
/// fails closed). Reads only the `event`, `user` and `outcome` fields.
pub fn shows_a_login() -> bool {
    use std::io::BufRead;
    for file in [rotated_path(), path()] {
        let f = match std::fs::File::open(&file) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return true,
        };
        for line in std::io::BufReader::new(f).lines() {
            let Ok(line) = line else { return true };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            let s = |k: &str| v.get(k).and_then(serde_json::Value::as_str).unwrap_or("");
            let user = s("user").trim();
            if s("outcome") == "ok" && !s("event").is_empty() && !user.is_empty() && user != "owner-token" && user != "-" {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.46.20: a typed name that matches no login is written as
    /// `unknown` on every sign-in line (a pasted password never lands in
    /// the log); a real login keeps its name; other events are untouched.
    #[test]
    fn a_typed_name_that_is_no_login_is_written_as_unknown() {
        let _home = crate::test_env::TempHome::new();
        crate::connect_users::add_user("realperson", "password123").expect("add");
        // add_user writes its own audit line(s); only ours are checked.
        let before = read_all().expect("rows").len();
        let pasted = "Tr0ub4dor&3-my-actual-password";
        for outcome in ["bad_creds", "locked", "rate_limited", "ok"] {
            try_record(&AuditEvent::new("login", pasted, outcome, "lan", "198.51.100.7", "web")).expect("record");
        }
        try_record(&AuditEvent::new("device-password-ticket", pasted, "bad_creds", "tunnel", "-", "api")).expect("record");
        try_record(&AuditEvent::new("login", "  RealPerson ", "bad_creds", "lan", "-", "api")).expect("record");
        try_record(&AuditEvent::new("login", "", "bad_creds", "lan", "-", "api")).expect("record");
        try_record(&AuditEvent::new("set-password", "someone-else", "ok", "loopback", "-", "cli")).expect("record");
        let text = std::fs::read_to_string(path()).expect("audit file");
        assert!(!text.contains(pasted), "{text}");
        let rows = read_all().expect("rows");
        let users: Vec<&str> = rows[before..].iter().map(|r| r["user"].as_str().expect("user")).collect();
        let u = UNKNOWN_USERNAME;
        assert_eq!(users, [u, u, u, u, u, "RealPerson", "", "someone-else"]);
        assert_eq!(UNKNOWN_USERNAME, crate::compliance::collectors::access::UNKNOWN_USERNAME, "one value for both");
    }
    use crate::tunnel::test_support::with_temp_home;

    fn ev(user: &str, outcome: &str) -> AuditEvent {
        AuditEvent::new("login", user, outcome, "tunnel", "-", "api")
    }

    #[test]
    fn record_appends_json_lines_and_tail_reads_them_oldest_first() {
        with_temp_home(|| {
            for u in ["alice", "bob"] {
                crate::connect_users::add_user(u, "password123").expect("a real login");
            }
            // add_user may write its own audit lines: start the log from ours.
            let _ = std::fs::remove_file(path());
            try_record(&ev("alice", "ok")).expect("append 1");
            try_record(&ev("bob", "bad_creds")).expect("append 2");
            try_record(&AuditEvent::new(
                "logout",
                "alice",
                "ok",
                "edge:k2-edge-test",
                "203.0.113.9",
                "web",
            ))
            .expect("append 3");
            let all = tail(10).expect("tail");
            assert_eq!(all.len(), 3);
            assert_eq!(all[0]["user"], "alice");
            assert_eq!(all[0]["outcome"], "ok");
            assert_eq!(all[0]["event"], "login");
            assert_eq!(all[1]["user"], "bob");
            assert_eq!(all[2]["ingress"], "edge:k2-edge-test");
            assert_eq!(all[2]["ip"], "203.0.113.9");
            assert_eq!(all[2]["client"], "web");
            assert!(all[0]["ts"].as_str().unwrap().ends_with('Z'));
            let last = tail(1).expect("tail 1");
            assert_eq!(last.len(), 1);
            assert_eq!(last[0]["event"], "logout");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(path()).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "audit log must be 0600");
            }
        });
    }

    #[test]
    fn record_detail_keeps_the_login_fields_and_adds_detail() {
        with_temp_home(|| {
            try_record_detail(
                &AuditEvent::new("mail-sieve-removed", "a@b.test", "removed", "daemon", "-", "daemon"),
                serde_json::json!({ "script": "mine", "targets": [{"action": "redirect", "domain": "outside.test"}] }),
            )
            .expect("append");
            let all = tail(5).expect("tail");
            assert_eq!(all.len(), 1);
            assert_eq!(all[0]["event"], "mail-sieve-removed");
            assert_eq!(all[0]["user"], "a@b.test");
            assert_eq!(all[0]["outcome"], "removed");
            assert_eq!(all[0]["detail"]["script"], "mine");
            assert_eq!(all[0]["detail"]["targets"][0]["domain"], "outside.test");
            assert!(all[0]["ts"].as_str().expect("ts").ends_with('Z'));
        });
    }

    #[test]
    fn user_is_trimmed_capped_and_control_free() {
        let long = format!("  {}\n", "x".repeat(200));
        let u = clean_user(&long);
        assert_eq!(u.len(), MAX_USER_CHARS);
        assert!(!u.contains('\n'));
        assert_eq!(clean_user("  Bob  "), "Bob");
    }

    #[test]
    fn clamp_tail_bounds() {
        assert_eq!(clamp_tail(None), DEFAULT_TAIL);
        assert_eq!(clamp_tail(Some(0)), 1);
        assert_eq!(clamp_tail(Some(7)), 7);
        assert_eq!(clamp_tail(Some(999_999)), MAX_TAIL);
    }

    #[test]
    fn rotates_at_cap_and_tail_spans_generations() {
        with_temp_home(|| {
            for u in ["first", "second"] {
                crate::connect_users::add_user(u, "password123").expect("a real login");
            }
            // add_user may write its own audit lines: start the log from ours.
            let _ = std::fs::remove_file(path());
            try_record(&ev("first", "ok")).expect("append");
            // Inflate the live file past the cap, then append: the live
            // file must rotate to `.1` and the new line lands in a fresh file.
            {
                let mut f = std::fs::OpenOptions::new().append(true).open(path()).unwrap();
                let filler = vec![b'x'; ROTATE_BYTES as usize];
                f.write_all(&filler).unwrap();
                f.write_all(b"\n").unwrap();
            }
            try_record(&ev("second", "ok")).expect("append after cap");
            assert!(rotated_path().exists(), "rotated generation must exist");
            let live = std::fs::read_to_string(path()).unwrap();
            assert_eq!(live.lines().count(), 1, "live file starts fresh");
            assert!(live.contains("\"second\""));
            // Tail spans: the rotated file's parseable line + the live line.
            let all = tail(10).expect("tail");
            assert_eq!(all.len(), 2, "filler line is skipped; both records seen");
            assert_eq!(all[0]["user"], "first");
            assert_eq!(all[1]["user"], "second");
        });
    }
}
