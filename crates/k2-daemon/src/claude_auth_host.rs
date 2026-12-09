//! Phase 2 Unit 5 — Claude Code authentication scheduler ownership
//! moved from Tauri to the daemon.
//!
//! Tauri's pre-Unit-5 `src-tauri/src/commands/claude_auth.rs` did all
//! of:
//!   1. Read OAuth credentials from the macOS Keychain (preferred) or
//!      `~/.claude/.credentials.json` (fallback).
//!   2. Compute their state (valid / expiring / expired / missing).
//!   3. Perform the OAuth refresh-token POST against
//!      `platform.claude.com` and write the new tokens back to the
//!      same two stores.
//!   4. Install / uninstall the launchd plist
//!      (`~/Library/LaunchAgents/dev.k2.claude-auth.plist`)
//!      that runs `~/.k2/claude-auth-refresh.sh` every 20 minutes.
//!
//! Post-Unit-5, all four responsibilities live here so the refresh
//! still happens when Tauri is closed. Routes:
//!
//! - `GET  /cli/claude-auth/status` — credential state + scheduler-installed flag.
//! - `POST /cli/claude-auth/refresh-now` — immediate OAuth refresh.
//! - `POST /cli/claude-auth/install-scheduler` — write plist + load.
//! - `POST /cli/claude-auth/uninstall-scheduler` — unload + delete.
//!
//! ## Keychain access from a daemon process
//!
//! Verified by the Unit 5 spike: a foreground daemon binary launched
//! from a user shell can read the same `Claude Code-credentials`
//! Keychain entry that Tauri's command did. LaunchAgents run in the
//! same user GUI session as Tauri (unlike LaunchDaemons in the system
//! session), so the same access works post-install.
//!
//! ## TODO Phase 2.1
//!
//! The shell script the plist invokes (`claude-auth-refresh.sh`)
//! still does its own OAuth dance via `curl + python3` — the same
//! pre-Unit-5 implementation. Phase 2.1's CLI verb cleanup is the
//! right time to point the scheduler at `k2 claude-auth refresh`
//! (which would HTTP-POST to the daemon's `/cli/claude-auth/refresh-now`
//! route) instead of the standalone shell script. Until then we
//! keep the bash script as-is to avoid coupling the scheduler's
//! refresh path to the daemon being alive — a daemon crash mid-
//! refresh is acceptable failure mode for a 20-minute polling job
//! but a scheduler that depends on the daemon for every fire is
//! not. Left as a `TODO Phase 2.1` marker.
//!
//! ## Retired for the ACTIVE login (0.45.0, LLM login wallet)
//!
//! K2 must never refresh the login that is live in Claude's own store:
//! the CLI refreshes it, refresh tokens rotate, and a refresh behind the
//! CLI's back invalidates the CLI's copy. So `refresh-now` and
//! `install-scheduler` now refuse (`410 retired`) and teach where the
//! refresh moved: the wallet keep-warm loop refreshes IDLE logins only
//! (`k2_core::llm_accounts::wallet::claude_refresh_slot`, Claude's own
//! grant shape: JSON body, client id from the binary, `expiresAt` in
//! milliseconds — this file read it as seconds, so its refresh never
//! fired), never under air-gap. `status` and `uninstall-scheduler` stay
//! so an existing legacy scheduler can be seen and removed.

use std::fs;
use std::path::PathBuf;

use crate::cli_response::CliResponse;
use k2_core::product_name;

// ── Constants ───────────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";
const EXPIRY_BUFFER_SECS: i64 = 300; // 5 minutes

#[cfg(target_os = "macos")]
const PLIST_LABEL: &str = k2_core::brand::ids::LAUNCHD_CLAUDE_AUTH;

// ── Credential helpers ──────────────────────────────────────────────────

struct RawCredentials {
    expires_at: i64,
}

fn credentials_file() -> PathBuf {
    k2_core::paths::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude/.credentials.json")
}

fn read_credentials() -> Option<RawCredentials> {
    #[cfg(target_os = "macos")]
    {
        if let Some(creds) = read_keychain_credentials() {
            return Some(creds);
        }
    }
    read_file_credentials()
}

#[cfg(target_os = "macos")]
fn read_keychain_credentials() -> Option<RawCredentials> {
    let output = k2_core::bg_proc::command("security")
        .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    parse_credential_json(raw.trim())
}

fn read_file_credentials() -> Option<RawCredentials> {
    let path = credentials_file();
    let raw = fs::read_to_string(&path).ok()?;
    parse_credential_json(&raw)
}

fn parse_credential_json(raw: &str) -> Option<RawCredentials> {
    let json: serde_json::Value = serde_json::from_str(raw).ok()?;
    let oauth = json.get("claudeAiOauth")?;
    let access_token = oauth.get("accessToken")?.as_str()?.to_string();
    let refresh_token = oauth.get("refreshToken")?.as_str()?;
    let expires_at = oauth.get("expiresAt")?.as_i64()?;
    if access_token.is_empty() || refresh_token.is_empty() {
        return None;
    }
    // Claude ended that sign-in (time limit): signed out.
    if k2_core::llm_accounts::store::claude_login_ended(oauth, chrono::Utc::now().timestamp()).is_some() {
        return None;
    }
    Some(RawCredentials { expires_at })
}

fn compute_auth_state(expires_at: i64) -> (String, i64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let remaining = expires_at - now;
    let state = if remaining > EXPIRY_BUFFER_SECS {
        "valid"
    } else if remaining > 0 {
        "expiring"
    } else {
        "expired"
    };
    (state.to_string(), remaining)
}

// ── Scheduler helpers ───────────────────────────────────────────────────

fn k2_home_dir() -> PathBuf {
    k2_core::paths::k2_home()
}

fn refresh_script_path() -> PathBuf {
    k2_home_dir().join("claude-auth-refresh.sh")
}

#[cfg(target_os = "macos")]
fn plist_path() -> PathBuf {
    k2_core::paths::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(format!("Library/LaunchAgents/{PLIST_LABEL}.plist"))
}

fn is_scheduler_installed() -> bool {
    #[cfg(target_os = "macos")]
    {
        let plist = plist_path();
        if !plist.exists() {
            return false;
        }
        return k2_core::bg_proc::command("launchctl")
            .args(["list", PLIST_LABEL])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    }

    #[cfg(target_os = "linux")]
    {
        return k2_core::bg_proc::command("crontab")
            .args(["-l"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.contains("k2so-claude-auth-refresh"))
            .unwrap_or(false);
    }

    #[allow(unreachable_code)]
    false
}

#[cfg(target_os = "macos")]
fn uninstall_launchd() -> Result<(), String> {
    let plist = plist_path();
    if plist.exists() {
        let _ = k2_core::bg_proc::command("launchctl")
            .args(["unload", &plist.to_string_lossy()])
            .output();
        fs::remove_file(&plist)
            .map_err(|e| format!("Failed to remove plist: {}", e))?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn uninstall_crontab() -> Result<(), String> {
    let existing = k2_core::bg_proc::command("crontab")
        .args(["-l"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                String::from_utf8(o.stdout).ok()
            } else {
                None
            }
        })
        .unwrap_or_default();
    let new_crontab: String = existing
        .lines()
        .filter(|l| !l.contains("k2so-claude-auth-refresh"))
        .collect::<Vec<&str>>()
        .join("\n")
        + "\n";
    let mut child = k2_core::bg_proc::command("crontab")
        .args(["-"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn crontab: {}", e))?;
    use std::io::Write;
    child
        .stdin
        .as_mut()
        .ok_or("Failed to open crontab stdin")?
        .write_all(new_crontab.as_bytes())
        .map_err(|e| format!("Failed to write crontab: {}", e))?;
    child.wait().map_err(|e| format!("crontab wait failed: {}", e))?;
    Ok(())
}

// ── Public route handlers ───────────────────────────────────────────────

/// Handler for `GET /cli/claude-auth/status`.
///
/// Response shape (camelCase, matches the pre-Unit-5 Tauri command so
/// the renderer needs no shape change):
/// ```json
/// {
///   "state": "valid" | "expiring" | "expired" | "missing",
///   "expiresAt": <unix-secs> | null,
///   "secondsRemaining": <i64> | null,
///   "schedulerInstalled": bool
/// }
/// ```
pub fn handle_status() -> CliResponse {
    let scheduler_installed = is_scheduler_installed();
    let mut body = match read_credentials() {
        Some(creds) => {
            let (state, remaining) = compute_auth_state(creds.expires_at);
            serde_json::json!({
                "state": state,
                "expiresAt": creds.expires_at,
                "secondsRemaining": remaining,
                "schedulerInstalled": scheduler_installed,
            })
        }
        None => serde_json::json!({
            "state": "missing",
            "expiresAt": null,
            "secondsRemaining": null,
            "schedulerInstalled": scheduler_installed,
        }),
    };
    body["retired"] = serde_json::json!(true);
    body["hint"] = serde_json::json!(RETIRED_HINT);
    CliResponse::ok_json(body.to_string())
}

/// Why the active-login refresher is gone, and where refresh lives now.
pub const RETIRED_HINT: &str = concat!(product_name!(), " no longer refreshes the server default Claude subscription: Claude refreshes it itself. \
", product_name!(), " keeps your other saved subscriptions fresh (Settings → Language Models → Subs / Tokens). Remove the old background refresher with uninstall-scheduler.");

fn retired() -> CliResponse {
    CliResponse {
        status: "410 Gone",
        content_type: "application/json",
        body: serde_json::json!({"error": {"code": "retired", "hint": RETIRED_HINT}}).to_string(),
    }
}

/// Handler for `POST /cli/claude-auth/refresh-now`: `410 retired`.
pub fn handle_refresh_now() -> CliResponse {
    // Retired (0.45.0): never refresh the active login behind Claude.
    retired()
}

/// Handler for `POST /cli/claude-auth/install-scheduler`: `410 retired`.
pub fn handle_install_scheduler() -> CliResponse {
    // Retired (0.45.0): the scheduler refreshed the active login.
    retired()
}

/// Handler for `POST /cli/claude-auth/uninstall-scheduler`.
///
/// macOS: `launchctl unload` + delete plist + delete script.
/// Linux: remove the marker line from crontab.
///
/// Idempotent — succeeds on a system that never had the scheduler
/// installed.
pub fn handle_uninstall_scheduler() -> CliResponse {
    #[cfg(target_os = "macos")]
    {
        if let Err(e) = uninstall_launchd() {
            return CliResponse::bad_request(e);
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Err(e) = uninstall_crontab() {
            return CliResponse::bad_request(e);
        }
    }

    let script = refresh_script_path();
    if script.exists() {
        let _ = fs::remove_file(&script);
    }

    CliResponse::ok_json(r#"{"success":true}"#.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_auth_state_classifies_correctly() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let (state, _) = compute_auth_state(now + 3600);
        assert_eq!(state, "valid");
        let (state, _) = compute_auth_state(now + 60);
        assert_eq!(state, "expiring");
        let (state, _) = compute_auth_state(now - 10);
        assert_eq!(state, "expired");
    }

    #[test]
    fn parse_credential_json_extracts_oauth_fields() {
        let raw = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":1234}}"#;
        let parsed = parse_credential_json(raw).expect("should parse");
        assert_eq!(parsed.expires_at, 1234);
    }

    #[test]
    fn parse_credential_json_rejects_empty_tokens() {
        let raw = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0}}"#;
        assert!(parse_credential_json(raw).is_none());
    }

    #[test]
    fn parse_credential_json_rejects_an_ended_login() {
        let raw = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":1234,"loginEnded":"time_limit"}}"#;
        assert!(parse_credential_json(raw).is_none());
    }

    #[test]
    fn parse_credential_json_returns_none_on_missing_oauth_block() {
        let raw = r#"{"otherKey":1}"#;
        assert!(parse_credential_json(raw).is_none());
    }
}
