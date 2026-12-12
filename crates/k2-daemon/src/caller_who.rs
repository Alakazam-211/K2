//! Shared caller-identity and workspace-lookup plumbing for daemon route
//! handlers.
//!
//! Extracted out of compute routing (compile-speed slice G0) so the ~150
//! non-compute route modules that classify a caller ([`Who`],
//! [`who_from_tcp`], [`who_from_cell`]) or resolve a workspace ([`Ws`],
//! [`ws_handle`], [`ws_by_id`], [`ws_by_token`]) do not couple to the
//! compute subsystem.

use k2_core::connect_users::Role;

pub use k2_daemon_ctx::refusal::{no, refusal_response, status_line, Refusal, R};

// ── who is calling ───────────────────────────────────────────────────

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

impl Who {
    pub fn label(&self) -> String {
        match self {
            Who::Owner => "owner".into(),
            Who::Login { username, .. } => format!("login:{username}"),
            Who::Agent { project_id, .. } => format!("agent:{}", ws_handle(project_id)),
            Who::Shell { project_id, .. } => format!("shell:{}", ws_handle(project_id)),
            Who::Wrong => "wrong-credential".into(),
            Who::Invalid => "-".into(),
        }
    }

    pub fn passport(&self) -> Option<(&str, &str)> {
        match self {
            Who::Agent { project_id, session_id } | Who::Shell { project_id, session_id } => {
                Some((project_id.as_str(), session_id.as_str()))
            }
            _ => None,
        }
    }

    pub fn is_owner(&self) -> bool {
        matches!(self, Who::Owner | Who::Login { role: Role::Owner, .. })
    }

    pub fn is_admin(&self) -> bool {
        matches!(
            self,
            Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. }
        )
    }
}

fn from_session(session_id: &str, principal: &crate::session_token::HookPrincipal) -> Who {
    match crate::sidecar_routes::caller_from_session(session_id, principal) {
        crate::sidecar_routes::Caller::Agent(a) => Who::Agent {
            project_id: a.project_id,
            session_id: session_id.to_string(),
        },
        crate::sidecar_routes::Caller::Shell { project_id } => Who::Shell {
            project_id,
            session_id: session_id.to_string(),
        },
        _ => Who::Wrong,
    }
}

/// Classify a TCP caller (the dispatcher's effective auth query).
pub fn who_from_tcp(query: &str, bearer: Option<&str>, owner_token: &str) -> Who {
    let presented = crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");
    if presented.is_empty() {
        return Who::Invalid;
    }
    if k2_core::skin::is_skin_token(presented) || presented.starts_with("k2sk_") {
        return Who::Wrong;
    }
    if crate::routes::http::ct_eq_token(presented, owner_token) {
        return Who::Owner;
    }
    if let Some(username) = k2_core::connect_users::validate_session(presented) {
        // V10: an unreadable role fails closed to the lowest.
        let role = k2_core::connect_users::role_for_user(&username).unwrap_or(Role::VoiceChat);
        return Who::Login { username, role };
    }
    // Any valid passport is classified (even on an owner route) so the
    // refusal can teach `owner_only` instead of a bare 403.
    if let Some(v) = crate::session_token::validate_hook(presented) {
        return from_session(&v.session_id, &v.principal);
    }
    Who::Invalid
}

/// Classify a per-cell socket caller.
pub fn who_from_cell(session_id: &str, principal: &crate::session_token::HookPrincipal) -> Who {
    from_session(session_id, principal)
}

// ── workspace lookup helpers ─────────────────────────────────────────

pub fn ws_handle(project_id: &str) -> String {
    k2_core::workspace_session_handles::workspace_address_name_shared(project_id)
        .unwrap_or_else(|_| project_id.to_string())
}

#[derive(Debug, Clone)]
pub struct Ws {
    pub id: String,
    pub path: String,
    pub handle: String,
}

pub fn ws_by_id(id: &str) -> Option<Ws> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let p = k2_core::db::schema::Project::get(&conn, id).ok()?;
    let handle = k2_core::workspace_session_handles::workspace_address_name(&conn, &p.id)
        .unwrap_or_else(|_| p.id.clone());
    Some(Ws {
        id: p.id,
        path: p.path,
        handle,
    })
}

pub fn ws_by_token(token: &str) -> Option<Ws> {
    let t = token.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(w) = ws_by_id(t) {
        return Some(w);
    }
    let path = crate::workspace_msg::resolve_workspace(t).or_else(|| {
        t.starts_with('/')
            .then(|| dunce::canonicalize(&t).ok())
            .flatten()
            .and_then(|c| crate::workspace_msg::resolve_workspace(&c.to_string_lossy()))
    })?;
    let id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)?
    };
    ws_by_id(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_owner_and_admin_predicates() {
        assert!(Who::Owner.is_owner());
        assert!(Who::Owner.is_admin());

        let login_owner = Who::Login {
            username: "acme".into(),
            role: Role::Owner,
        };
        assert!(login_owner.is_owner());
        assert!(login_owner.is_admin());

        let login_admin = Who::Login {
            username: "acme".into(),
            role: Role::Admin,
        };
        assert!(!login_admin.is_owner());
        assert!(login_admin.is_admin());

        let login_member = Who::Login {
            username: "acme".into(),
            role: Role::Member,
        };
        assert!(!login_member.is_owner());
        assert!(!login_member.is_admin());

        let login_vc = Who::Login {
            username: "acme".into(),
            role: Role::VoiceChat,
        };
        assert!(!login_vc.is_owner());
        assert!(!login_vc.is_admin());

        let agent = Who::Agent {
            project_id: "p1".into(),
            session_id: "s1".into(),
        };
        assert!(!agent.is_owner());
        assert!(!agent.is_admin());
        assert_eq!(agent.passport(), Some(("p1", "s1")));

        let shell = Who::Shell {
            project_id: "p2".into(),
            session_id: "s2".into(),
        };
        assert!(!shell.is_owner());
        assert!(!shell.is_admin());
        assert_eq!(shell.passport(), Some(("p2", "s2")));

        assert_eq!(Who::Owner.passport(), None);
        assert_eq!(Who::Wrong.passport(), None);
        assert_eq!(Who::Invalid.passport(), None);
    }

    #[test]
    fn who_labels_for_non_db_variants() {
        assert_eq!(Who::Owner.label(), "owner");
        assert_eq!(
            Who::Login {
                username: "globex".into(),
                role: Role::Admin
            }
            .label(),
            "login:globex"
        );
        assert_eq!(Who::Wrong.label(), "wrong-credential");
        assert_eq!(Who::Invalid.label(), "-");
    }

    #[test]
    fn who_from_tcp_classifies_owner_wrong_and_empty() {
        assert_eq!(who_from_tcp("", None, "owner-secret"), Who::Invalid);
        assert_eq!(
            who_from_tcp("token=owner-secret", None, "owner-secret"),
            Who::Owner
        );
        assert_eq!(
            who_from_tcp("", Some("owner-secret"), "owner-secret"),
            Who::Owner
        );
        assert_eq!(
            who_from_tcp("token=k2sk_abcdef", None, "owner-secret"),
            Who::Wrong
        );
        assert_eq!(
            who_from_tcp("", Some("k2skn_abcdef"), "owner-secret"),
            Who::Wrong
        );
    }
}
