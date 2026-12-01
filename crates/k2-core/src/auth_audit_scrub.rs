//! 0.46.20, once: scrub typed names that match no account out of the
//! auth-audit lines K2 wrote before it recorded them as `unknown`.
//!
//! Before 0.46.20 a failed sign-in line (`login`, `device-password-ticket`)
//! recorded the username as typed, so a password pasted into the username
//! box could sit in `auth-audit.jsonl` (and its rotated `.1`). On the first
//! start of 0.46.20 this rewrites the `user` of every such line whose name
//! matches no current or former account to `unknown`
//! ([`crate::auth_audit::UNKNOWN_USERNAME`], the value the compliance
//! collector already reads for a failed line with no matching account):
//!
//! - A **former** account is a name the log itself shows was one: the
//!   `user` of a successful (`ok`) sign-in line, or of any line that isn't
//!   a typed-name event (those name accounts the server resolved).
//! - Only the `user` field of the matching lines changes. Every other line
//!   keeps its bytes; no line is added, dropped or moved; every `ts` stays.
//! - Each file is replaced in place: a temp file beside it, owner-only
//!   (0600), then a rename, under the audit log's own write lock.
//! - Then one declared line is appended: event `auth-audit-rewrite` with
//!   the count, the files and the reason in `detail`, through the normal
//!   [`auth_audit::try_record_detail`] (never a raw append), so a reader
//!   of the log (the compliance collectors) sees a declared event, not a
//!   gap.
//! - A marker (`~/.k2/auth-audit-scrub-0.46.20.done`) makes it run once.
//!
//! auth-audit is not hash-chained: nothing hashes its lines (the card
//! answer anchors written into it carry hashes of `card_answers` rows,
//! and those lines are never typed-name events, so they are not touched).

use std::collections::HashSet;
use std::path::PathBuf;

use crate::auth_audit::{self, TYPED_USER_EVENTS, UNKNOWN_USERNAME};

/// The event of the declared line.
pub const REWRITE_EVENT: &str = "auth-audit-rewrite";

/// `~/.k2/auth-audit-scrub-0.46.20.done`: present once the scrub ran.
pub fn marker_path() -> PathBuf {
    crate::paths::k2_home().join("auth-audit-scrub-0.46.20.done")
}

fn norm(name: &str) -> Option<String> {
    crate::connect_users::normalize_username(name).ok()
}

/// What the scrub did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scrubbed {
    /// Lines whose `user` became `unknown`, across both files.
    pub rewritten: usize,
    /// The files it rewrote (only those with a change).
    pub files: Vec<String>,
}

/// Run the scrub unless its marker is there. `Ok(None)`: it already ran.
pub fn scrub_once() -> Result<Option<Scrubbed>, String> {
    let marker = marker_path();
    if marker.exists() {
        return Ok(None);
    }
    let done = auth_audit::with_files_locked(|paths| {
        let lines_of: Vec<Option<String>> = paths
            .iter()
            .map(|p| match std::fs::read_to_string(p) {
                Ok(t) => Ok(Some(t)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("read {}: {e}", p.display())),
            })
            .collect::<Result<_, String>>()?;
        // Names the server knows were accounts: today's, and what the log shows.
        let mut known: HashSet<String> = crate::connect_users::list_users()
            .map_err(|e| format!("read the logins: {e}"))?
            .into_iter()
            .filter_map(|u| norm(&u.username))
            .collect();
        for text in lines_of.iter().flatten() {
            for v in text.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()) {
                let (event, user) = (v["event"].as_str().unwrap_or(""), v["user"].as_str().unwrap_or(""));
                if !TYPED_USER_EVENTS.contains(&event) || v["outcome"] == "ok" {
                    known.extend(norm(user));
                }
            }
        }
        let mut out = Scrubbed { rewritten: 0, files: Vec::new() };
        for (path, text) in paths.iter().zip(lines_of) {
            let Some(text) = text else { continue };
            let mut changed = 0usize;
            let mut next = String::with_capacity(text.len());
            for line in text.split_inclusive('\n') {
                let body = line.trim_end_matches('\n');
                let rewritten = serde_json::from_str::<serde_json::Value>(body).ok().and_then(|mut v| {
                    let event = v["event"].as_str()?;
                    let user = v["user"].as_str()?;
                    let unmatched = TYPED_USER_EVENTS.contains(&event)
                        && !user.is_empty()
                        && user != UNKNOWN_USERNAME
                        && !norm(user).is_some_and(|n| known.contains(&n));
                    unmatched.then(|| {
                        v["user"] = serde_json::Value::String(UNKNOWN_USERNAME.to_string());
                        v.to_string()
                    })
                });
                match rewritten {
                    Some(new) => {
                        changed += 1;
                        next.push_str(&new);
                        if line.ends_with('\n') {
                            next.push('\n');
                        }
                    }
                    None => next.push_str(line),
                }
            }
            if changed > 0 {
                crate::fs_atomic::atomic_write_private(path, next.as_bytes())
                    .map_err(|e| format!("rewrite {}: {e}", path.display()))?;
                out.rewritten += changed;
                out.files.push(path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string());
            }
        }
        Ok(out)
    })?;
    if done.rewritten > 0 {
        let ev = auth_audit::AuditEvent::new(REWRITE_EVENT, "-", "ok", "-", "-", "-");
        auth_audit::try_record_detail(
            &ev,
            serde_json::json!({
                "rewritten": done.rewritten,
                "files": done.files,
                "field": "user",
                "to": UNKNOWN_USERNAME,
                "events": TYPED_USER_EVENTS,
                "reason": "typed sign-in names that match no current or former account (a password pasted into the username box)",
                "version": "0.46.20",
            }),
        )?;
    }
    crate::fs_atomic::atomic_write_private(&marker, crate::log_timestamp().as_bytes())
        .map_err(|e| format!("write {}: {e}", marker.display()))?;
    Ok(Some(done))
}

#[cfg(test)]
#[path = "auth_audit_scrub_tests.rs"]
mod tests;
