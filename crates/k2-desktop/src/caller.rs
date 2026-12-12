//! Caller classification passed from `k2-daemon` into desktop route handlers.

use k2_core::connect_users::Role;

/// Mirrors `k2_daemon::caller_who::Who` without depending back on `k2-daemon`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// The owner daemon token (a terminal outside the app, a script).
    Owner,
    /// A Connect login (its floor already cleared `role_gate`).
    Login { username: String, role: Role },
    /// A harness session's passport.
    Agent { project_id: String, session_id: String },
    /// A plain shell tab's passport (a human typing inside the app).
    Shell { project_id: String, session_id: String },
    /// App pass, API key, API session.
    Wrong,
    Invalid,
}

/// Resolve a workspace's address handle (`k2-core` lookup).
pub fn ws_handle(project_id: &str) -> String {
    k2_core::workspace_session_handles::workspace_address_name_shared(project_id)
        .unwrap_or_else(|_| project_id.to_string())
}
