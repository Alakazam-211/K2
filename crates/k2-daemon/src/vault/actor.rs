//! Who is calling a vault route, in vault terms.
//!
//! - Owner token → `Actor::Owner` (owner rights in 0.45.2; VS1 deferred).
//! - Connect login → `Actor::Login` with its role.
//! - Agent passport **and** K2 shell-tab passport → `Actor::Agent`
//!   (agent-level, KV15), with the workspace's `vault_manage` switch.
//! - App passes, API cells, bad tokens → refused.
//!
//! Plus the **person channel** (VS2): some steps (recovery key,
//! vault confirm password) are for people only. A Connect login is a
//! person; so is a `k2 vault …` run on the vault socket from a terminal
//! outside K2 (peer not one of the daemon's own processes, see
//! `human.rs`). The raw owner token over TCP is not.

use k2_vault::{Actor, AgentActor, Role, VaultError};

use crate::sidecar_routes::Caller;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// TCP or cell socket with no proof of a person.
    Plain,
    /// A Connect login (password at login, cookie session).
    Login,
    /// The vault socket, from a terminal outside K2's own processes.
    Tty,
}

impl Channel {
    pub fn is_person(&self) -> bool {
        matches!(self, Channel::Login | Channel::Tty)
    }

}

/// A vault caller: the actor plus how it reached us.
#[derive(Debug, Clone)]
pub struct VaultCaller {
    pub actor: Actor,
    pub channel: Channel,
    /// The calling session's id (passports), for session scope and
    /// placeholders.
    pub session_id: Option<String>,
}

impl VaultCaller {
    pub fn is_passport(&self) -> bool {
        matches!(self.actor, Actor::Agent(_))
    }

    pub fn workspace_id(&self) -> Option<&str> {
        self.actor.agent().map(|a| a.workspace_id.as_str())
    }

    /// A `k2 job` run's passport (selector `job-<run id>`, item 5).
    pub fn is_job(&self) -> bool {
        self.is_passport()
            && self.session_id.as_deref().is_some_and(|s| s.starts_with(crate::session_token::JOB_SID_PREFIX))
    }

    /// Who is asking at use time. A session passport is its session; a job
    /// run is `Requester::Job`, which reaches only `job:<name>` grants
    /// (Q13: no implicit workspace grants). A job passport whose run has
    /// ended is refused (it is revoked at run end anyway).
    pub fn requester(&self) -> Result<k2_vault::Requester, VaultError> {
        let a = self
            .actor
            .agent()
            .ok_or_else(|| VaultError::forbidden("use_as_agent", "this runs for an agent session or a job"))?;
        if self.is_job() {
            let sid = self.session_id.as_deref().unwrap_or_default();
            return match crate::jobs::live_run_for_session(sid) {
                Some(r) if r.workspace_id == a.workspace_id => {
                    Ok(k2_vault::Requester::Job { workspace_id: r.workspace_id, job_id: r.job_id, name: r.name })
                }
                _ => Err(VaultError::forbidden("job_run_ended", "this job run has ended")),
            };
        }
        Ok(k2_vault::Requester::Session { workspace_id: a.workspace_id.clone(), session_id: self.session_id.clone() })
    }
}

pub(crate) fn role_of(r: k2_core::connect_users::Role) -> Role {
    use k2_core::connect_users::Role as R;
    match r {
        R::Owner => Role::Owner,
        R::Admin => Role::Admin,
        _ => Role::Member,
    }
}

/// The `vault_manage` switch for a workspace (0149).
pub fn vault_manage(project_id: &str) -> bool {
    k2_core::workspace::settings::agents_can_manage_vault(project_id)
}

/// Map a validated caller. `session_id` is the passport's session.
pub fn from_caller(c: Caller, session_id: Option<String>) -> Result<VaultCaller, VaultError> {
    let (actor, channel) = match c {
        Caller::Owner => (Actor::Owner, Channel::Plain),
        Caller::Login { username } => {
            let role = k2_core::connect_users::role_for_user(&username)
                .ok_or_else(|| VaultError::new("unauthorized", 401, "that login no longer exists"))?;
            (Actor::Login { username, role: role_of(role) }, Channel::Login)
        }
        Caller::Shell { project_id } => (
            Actor::Agent(AgentActor {
                vault_manage: vault_manage(&project_id),
                workspace_id: project_id,
                session_id: session_id.clone(),
                shell: true,
            }),
            Channel::Plain,
        ),
        Caller::Agent(a) => (
            Actor::Agent(AgentActor {
                vault_manage: vault_manage(&a.project_id),
                workspace_id: a.project_id,
                session_id: session_id.clone(),
                shell: false,
            }),
            Channel::Plain,
        ),
        Caller::WrongCredential => {
            return Err(VaultError::forbidden(
                "wrong_credential",
                "app passes and API keys can't use the vault; agents and people can",
            ))
        }
        // C-4.3: the vault, its confirms and the people's writers refuse a
        // K5 Admin Agent outright, whatever the admin-agent guard said.
        Caller::AdminAgent(_) => {
            return Err(VaultError::forbidden(
                "admin_agent_person_only",
                "the vault is a person's: an admin agent never uses it on another agent's behalf",
            ))
        }
        Caller::Invalid => return Err(VaultError::new("unauthorized", 401, "invalid or missing token")),
    };
    Ok(VaultCaller { actor, channel, session_id })
}

/// TCP caller: like `sidecar_routes::caller_from_tcp`, keeping the
/// passport's session id.
pub fn from_tcp(path: &str, query: &str, bearer: Option<&str>, owner_token: &str) -> Result<VaultCaller, VaultError> {
    let presented = crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");
    let session_id = if presented.is_empty() || crate::routes::http::ct_eq_token(presented, owner_token) {
        None
    } else {
        crate::session_token::require_hook(presented, path).map(|v| v.session_id)
    };
    let c = crate::sidecar_routes::caller_from_tcp(path, query, bearer, owner_token);
    from_caller(c, session_id)
}

/// The request peer for a TCP vault call: a Connect login's session (a
/// hash of its token), so a check made in one session is spent there only.
/// The owner token over TCP carries nothing more (any process of this user
/// can present it, and TCP doesn't say which one calls).
pub fn tcp_peer(query: &str, bearer: Option<&str>, owner_token: &str) -> super::request_peer::Peer {
    let presented = crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");
    let bind = if !presented.is_empty() && !crate::routes::http::ct_eq_token(presented, owner_token) && k2_core::connect_users::validate_session(presented).is_some() {
        let h = k2_vault::crypto::hex(&k2_vault::crypto::sha256(presented.as_bytes()));
        format!("@login:{}", &h[..16])
    } else {
        String::new()
    };
    super::request_peer::Peer { bind, asker: None }
}
