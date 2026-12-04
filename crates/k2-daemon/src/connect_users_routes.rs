//! K2SO #617 — daemon route handlers for connect-user accounts + login.
//!
//! Two route families, two auth levels (enforced by the *dispatcher*, not
//! here — these handlers assume the gate already ran):
//!
//! - **`/cli/users/*`** (management — owner OR an Admin|Owner session at
//!   the gate; K2SO #629): provision + manage username+password accounts.
//!   `set-role` is Owner-only; `set-password`/`policy` stay owner-only.
//!   With the owner token, making a login an owner and setting any login's
//!   password (0.46.20: not only an owner login's) also take this
//!   computer's own user check ([`owner_login_gate`]).
//!   Bodies carry credentials so they stay out of URL logs.
//! - **`/cli/auth/login`** (PUBLIC — no token at the gate): how a remote
//!   connect-user trades username+password for a session token. On failure
//!   it returns a GENERIC 401 (never reveals whether the user exists) and
//!   the dispatcher adds a small fixed delay to blunt brute force.
//!
//! The actual account/session logic lives in
//! `k2_core::connect_users`; these are thin body-parse + shape wrappers
//! per the daemon-first contract.

use crate::cli_response::CliResponse;
use k2_core::{connect_users, product_name};
use k2_core::brand::{LOGIN_NAME, PRODUCT_NAME};

/// `GET /cli/users` → `{"users":[{username,createdAt,disabled,role,wasViewer}, ...]}`.
/// Redacted views only — never the password hash. `role` is the #629
/// permission tier ("owner" | "admin" | "member"). `wasViewer` is true for
/// an account that was a Viewer before the role was removed and was
/// disabled on the update; Settings offers "Enable as Member" for it.
pub fn handle_list() -> CliResponse {
    match connect_users::list_users() {
        Ok(views) => {
            // S32 K28: the login's never-reused id, so Admin Access can show
            // the Sew state of its own `connect` chat grant (subjectId = id).
            let ids: std::collections::HashMap<String, String> = connect_users::chat_member_facts()
                .unwrap_or_default()
                .into_iter()
                .map(|(id, username, _)| (username, id))
                .collect();
            // 0.46.8: rows whose password is temporary (someone else set
            // it; they choose their own at the next sign-in).
            let temporary = match connect_users::must_change_password_usernames() {
                Ok(s) => s,
                Err(e) => return CliResponse::internal_error(e),
            };
            // 0.46.10: a Voice & Chat only login's shares (agents' Threads,
            // Gardens), as people see them; empty lists for everyone else.
            let shares = match connect_users::shares_by_user() {
                Ok(s) => s,
                Err(e) => return CliResponse::internal_error(e),
            };
            // Re-key to camelCase wire shape (createdAt) for the client.
            let users: Vec<serde_json::Value> = views
                .iter()
                .map(|v| {
                    serde_json::json!({
                        "username": v.username,
                        "id": ids.get(&v.username),
                        "createdAt": v.created_at.to_rfc3339(),
                        "disabled": v.disabled,
                        "role": v.role.as_wire(),
                        "wasViewer": v.was_viewer,
                        // Settings → Admin Access → "Can clone" (D2).
                        // Owner rows are always allowed (shown locked on).
                        "canClone": v.can_clone || v.role == connect_users::Role::Owner,
                        // 0.46.0 person names: this row's own (null when
                        // unset); displayName = "First Last", else the
                        // username. Display only — `username` is the id.
                        "firstName": v.first_name,
                        "lastName": v.last_name,
                        "displayName": v.display_name,
                        // 0.46.8: a temporary password ("Temporary
                        // password" in Settings / `k2 users list`).
                        "mustChangePassword": temporary.contains(&v.username),
                        "shares": if v.role == connect_users::Role::VoiceChat {
                            crate::shared_routes::shares_view(&shares.get(&v.username).cloned().unwrap_or_default())
                        } else {
                            serde_json::json!({ "agents": [], "gardens": [] })
                        },
                    })
                })
                .collect();
            // 0.46.6: logins with a name K2 keeps for itself (`owner`,
            // `agent`), made before the rule, act as nobody; the doctor
            // line says what to do.
            let reserved: Vec<String> =
                views.iter().map(|v| v.username.clone()).filter(|u| connect_users::is_reserved_username(u)).collect();
            let mut out = serde_json::json!({ "users": users });
            if let Some(line) = connect_users::reserved_name_doctor_line(&reserved) {
                out["reservedNames"] = serde_json::json!(reserved);
                out["doctor"] = serde_json::json!([line]);
            }
            CliResponse::ok_json(out.to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

#[derive(serde::Deserialize)]
struct AddReq {
    username: String,
    password: String,
    /// K2 Cloud S1 forced first-login rotation. 0.46.8: absent = `true`
    /// (the person who made the login chose the password, so it is
    /// temporary); an explicit `false` keeps it (the owner making their
    /// own login, a service user, tests).
    #[serde(default, rename = "mustChangePassword")]
    must_change_password: Option<bool>,
    /// Optional: `"member"` (the default), `"voice_chat"` (0.46.10), or
    /// (0.46.20, an Owner only) `"admin"` / `"owner"`, each made at that
    /// role in the same write (V5). The retired `"viewer"` is a 400
    /// (prd-remove-viewer-role-v1.md RV4).
    #[serde(default)]
    role: Option<String>,
    /// Voice & Chat only shares (only with `role: "voice_chat"`): agent
    /// addresses whose Thread the login may read and post in, and Garden
    /// ids or names it may view read-only. Resolved to ids before anything
    /// is written; an unknown one is a 404 and no login is made.
    #[serde(default, rename = "shareAgents")]
    share_agents: Vec<String>,
    #[serde(default, rename = "shareGardens")]
    share_gardens: Vec<String>,
    /// Data sources (by name) the login may read on a shared Garden (M5).
    #[serde(default, rename = "shareSources")]
    share_sources: Vec<String>,
    /// Share an agent that holds more than a demo should (connections,
    /// vault grants, mail, compute, no permission prompts) anyway: the
    /// answer carries the warnings (security review H1).
    #[serde(default)]
    force: bool,
    /// A fixed password (M3): the person can't change it and is never asked
    /// to (a review login several people share). Absent: on for a
    /// `voice_chat` login unless `mustChangePassword: true` was sent, off
    /// for a Member (re-review L4, [`add_password_flags`]).
    #[serde(default, rename = "fixedPassword")]
    fixed_password: Option<bool>,
    /// Optional first / last name (0.46.0, `k2_core::person_name`): plain
    /// text, at most 64 characters. A bad value is a 400 and no user is
    /// created; `null` / `""` = unset.
    #[serde(default, rename = "firstName")]
    first_name: Option<String>,
    #[serde(default, rename = "lastName")]
    last_name: Option<String>,
    /// The owner token making an Admin or Owner login: a token from this
    /// computer's own user check for `admin:<username>` / `role:<username>`
    /// (else the check runs here), the same check as `/cli/users/set-role`
    /// (0.46.20).
    #[serde(default, rename = "confirmToken")]
    confirm_token: Option<String>,
}

/// `POST /cli/users/add` `{username,password[,mustChangePassword][,role][,firstName][,lastName]}`
/// → `{"success":true,"mustChangePassword":<bool>}` as the owner token
/// ([`handle_add_as`] with an Owner actor and the owner token's check).
pub fn handle_add(body: &[u8]) -> CliResponse {
    handle_add_as(connect_users::Role::Owner, true, body)
}

/// `POST /cli/users/add` for a resolved caller: `actor` is its permission
/// tier (owner token → Owner, else the login's role) and `by_owner_token`
/// says it is the owner token. The password is TEMPORARY unless the body
/// says `"mustChangePassword": false` (0.46.8): the new account is flagged
/// and its sessions are restricted to whoami / change-password / logout
/// until the person picks their own (K2 Cloud S1; every K2 sign-in runs the
/// shared rotation step).
///
/// `role` (default `member`): `member` and `voice_chat` for any caller who
/// manages people; `admin` and `owner` only for an Owner (the same rule as
/// `/cli/users/set-role`, [`connect_users::can_set_role`]), and an `owner`
/// made with the owner token takes this computer's own user check
/// ([`owner_login_gate`], `role:<username>`). `"viewer"` is a 400 with
/// [`connect_users::VIEWER_ROLE_REMOVED`].
///
/// All or nothing (0.46.20, the Steward's ruling after a refused owner add
/// left a Member behind): every refusal (the role rule, the shares, the
/// username and names, the password rules, a name already taken, then the
/// user check) comes before the one store write that makes the login at
/// its role. A refused add leaves no login and no password.
pub fn handle_add_as(actor: connect_users::Role, by_owner_token: bool, body: &[u8]) -> CliResponse {
    let req: AddReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let role = match req.role.as_deref() {
        None => connect_users::Role::Member,
        Some(raw) => match connect_users::Role::parse_wire(raw) {
            Ok(r) => r,
            Err(e) => return CliResponse::bad_request(e),
        },
    };
    // A new login starts from nothing: making it at a role is the change
    // Member -> role, under the set-role rule (an Admin makes a Member or a
    // Voice & Chat only login, never an Admin or an Owner).
    if !connect_users::can_set_role(actor, connect_users::Role::Member, role) {
        return CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({
                "error": "role_change_not_allowed",
                "message": ADMIN_ROLE_RULE,
            })
            .to_string(),
        };
    }
    let has_shares = !req.share_agents.is_empty() || !req.share_gardens.is_empty() || !req.share_sources.is_empty();
    if has_shares && role != connect_users::Role::VoiceChat {
        return CliResponse::bad_request("shareAgents, shareGardens and shareSources are only for a voice_chat login".to_string());
    }
    // V12/§9: a login the owner linked is the owner in Sew; it can't be
    // made Voice & Chat only.
    if role == connect_users::Role::VoiceChat && is_owner_linked_login(&req.username) {
        return CliResponse::bad_request(format!("'{}' is one of the owner's own logins; it can't be Voice & Chat only", req.username));
    }
    let mut shares = match crate::shared_routes::resolve_shares(&req.share_agents, &req.share_gardens, &req.share_sources) {
        Ok(s) => s,
        Err(r) => return r,
    };
    // H1: a shared agent must be a dedicated demo agent.
    let warnings = match crate::shared_routes::demo_agent_check(&mut shares, req.force) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (must, fixed) = add_password_flags(role, req.must_change_password, req.fixed_password);
    let new = connect_users::NewLogin { role: Some(role), must_change_password: must, shares: shares.clone(), fixed_password: fixed };
    // Every store refusal before this computer's user check, so nobody is
    // asked for an add that would be refused anyway.
    if let Err(e) = connect_users::check_new_login(
        &req.username,
        &req.password,
        req.first_name.as_deref(),
        req.last_name.as_deref(),
        &new,
    ) {
        return CliResponse::bad_request(e);
    }
    // 0.47.0: making an Admin or an Owner login takes no confirm; the role
    // rule above decides.
    let _ = (by_owner_token, &req.confirm_token);
    match connect_users::add_user_with_role(
        &req.username,
        &req.password,
        req.first_name.as_deref(),
        req.last_name.as_deref(),
        &new,
    ) {
        Ok(()) => {}
        Err(e) => return CliResponse::bad_request(e),
    }
    let mut body = serde_json::json!({ "success": true, "mustChangePassword": must, "role": role.as_wire(), "fixedPassword": fixed });
    if role == connect_users::Role::VoiceChat {
        body["shares"] = crate::shared_routes::shares_view(&shares);
        body["warnings"] = serde_json::json!(warnings);
        // M1: a shared agent's context is shared by every login.
        if let Some(n) = crate::shared_routes::shared_context_notice(&shares) {
            body["notice"] = serde_json::json!(n);
        }
    }
    CliResponse::ok_json(body.to_string())
}

/// The `add-user` auth-audit line for a `/cli/users/add` answer: target,
/// outcome, actor; a login that was made carries its role (0.46.20: an
/// Admin or Owner is that role from its first write).
pub fn audit_add(r: &CliResponse, target: &str, actor: &str, ingress: &str, client: &str) {
    let ok = r.status.starts_with("200");
    let outcome = if ok { "ok".to_string() } else { format!("rejected:{}", r.status.split_whitespace().next().unwrap_or("?")) };
    let event = k2_core::auth_audit::AuditEvent::new("add-user", target, outcome, ingress, "-", client).with_actor(actor);
    let role = ok
        .then(|| serde_json::from_str::<serde_json::Value>(&r.body).ok())
        .flatten()
        .and_then(|v| v.get("role").and_then(|x| x.as_str()).map(str::to_string));
    match role {
        Some(role) => {
            if let Err(e) = k2_core::auth_audit::try_record_detail(&event, serde_json::json!({ "role": role })) {
                k2_core::log_debug!("[auth_audit] WARN could not append audit record: {e}");
            }
        }
        None => k2_core::auth_audit::record(&event),
    }
}

/// `(mustChangePassword, fixedPassword)` for a new login from what the add
/// body said (re-review L4). A Voice & Chat only login is usually a shared
/// review login: its password is fixed and kept unless the body says
/// otherwise (`fixedPassword: false`, or `mustChangePassword: true`, which
/// asks for a temporary one and so isn't fixed). A Member's is temporary
/// (0.46.8) and not fixed unless the body says so. A fixed password is
/// never temporary.
pub fn add_password_flags(role: connect_users::Role, must: Option<bool>, fixed: Option<bool>) -> (bool, bool) {
    let fixed = match role {
        connect_users::Role::VoiceChat => fixed.unwrap_or(must != Some(true)),
        _ => fixed.unwrap_or(false),
    };
    let must_default = role != connect_users::Role::VoiceChat;
    (must.unwrap_or(must_default) && !fixed, fixed)
}

/// True when `username` is one of the owner's own logins (Settings →
/// General → Your account, the `ownerAccounts` setting). An owner-token
/// password reset on one of them is the owner changing their own
/// password, so it is not temporary.
fn is_owner_linked_login(username: &str) -> bool {
    // 0.46.20: the one link rule (listed AND an Owner or Admin login).
    k2_core::notify_prefs::People { users: Vec::new(), linked: k2_core::app_settings::load().owner_accounts }
        .is_linked(username)
}

#[derive(serde::Deserialize)]
struct RemoveReq {
    username: String,
}

/// `409 {"error":"last_owner","message":…}`: the change would leave the
/// server with no active Owner login (`connect_users::LAST_OWNER`). Every
/// caller gets it, the owner token too: the rule keeps people in owner
/// control whatever app or script asks.
pub fn last_owner_response() -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "error": connect_users::LAST_OWNER,
            "message": connect_users::LAST_OWNER_HINT,
        })
        .to_string(),
    }
}

/// `POST /cli/users/remove` `{username}` → `{"success":true}`.
///
/// `actor_role` is the resolved permission tier of the caller (owner token
/// → Owner; else the session user's role). The dispatcher already gated
/// `can_manage_users`; here we additionally enforce `can_act_on` so an
/// Admin cannot remove an Owner-role user (403). (K2SO #629)
pub fn handle_remove(actor_role: connect_users::Role, body: &[u8]) -> CliResponse {
    let req: RemoveReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    // Enforce the role hierarchy against the TARGET's stored role. A
    // missing target falls through to remove_user's own "not found".
    if let Some(target_role) = connect_users::role_for_user(&req.username) {
        if !connect_users::can_act_on(actor_role, target_role) {
            return CliResponse::forbidden();
        }
    }
    // The last active Owner login stays (checked inside the store write).
    match connect_users::remove_user_keeping_an_owner(&req.username) {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) if connect_users::is_last_owner_err(&e) => last_owner_response(),
        Err(e) => CliResponse::bad_request(e),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetPasswordReq {
    username: String,
    password: String,
    /// PRD connect-login-edge-only R1: when set, the target must rotate at
    /// next login (their sessions are revoked). Absent = `true` (someone
    /// else chose the password, so it is temporary). The caller's own
    /// login is never temporary, whatever this says (0.46.18).
    #[serde(default)]
    must_change_password: Option<bool>,
    /// The owner token (0.46.20: on any login): a token from this
    /// computer's own user check for `password:<username>` (else the check
    /// runs here).
    #[serde(default)]
    confirm_token: Option<String>,
}

/// The owner-login steps' gate (making an Owner or Admin, a login's
/// password or reset link, phones, remote desktop and its grants, the
/// person an agent acts for, the compliance settings). 0.46.20 asked this
/// computer's own user check here; since 0.47.0 the role
/// decides at each route and this only audits the step (a token from an
/// older client is ignored). Since it no longer checks anything, each
/// caller refuses passports before it: an agent's at every route, and a
/// K2 shell tab's wherever the step is a person's act in the app (Remote
/// desktop's grant to watch or control the screen refuses it first).
///
/// Kind `compliance-setting` (`/cli/compliance/settings`) binds the check to
/// the change itself: `username` is then its `key=value` pairs, kept in the
/// canonical form
/// ([`crate::vault_routes::presence::compliance_setting_pairs`]), case
/// included.
pub fn owner_login_gate(kind: &str, username: &str, token: Option<&str>) -> Result<(), CliResponse> {
    use crate::vault_routes::presence;
    let user = if kind == presence::COMPLIANCE_SETTING {
        presence::compliance_setting_pairs(username).unwrap_or_else(|_| username.trim().to_string())
    } else {
        connect_users::normalize_username(username).unwrap_or_else(|_| username.trim().to_ascii_lowercase())
    };
    let binding = format!("{kind}:{user}");
    presence::owner_login_change(&binding, token, "users").map_err(|e| CliResponse {
        status: crate::vault_routes::status_line(e.status),
        content_type: "application/json",
        body: serde_json::json!({
            "error": { "code": e.code, "hint": e.hint },
            "confirm": { "action": presence::OWNER_LOGIN, "secretId": binding },
        })
        .to_string(),
    })
}

/// The role rule's refusal, for `users add` and `users set-role` (0.47.0).
pub const ADMIN_ROLE_RULE: &str = "An Admin adds or makes Members, Voice & Chat only logins and Admins, and never changes an Admin or an Owner. Making an Owner is the Owner's.";

/// The login exists and is disabled now.
#[cfg(test)]
fn login_is_disabled(username: &str) -> bool {
    let Ok(u) = connect_users::normalize_username(username) else { return false };
    connect_users::list_users().unwrap_or_default().into_iter().any(|v| v.username == u && v.disabled)
}

/// Who is calling `POST /cli/users/set-password` (R1). Resolved by the
/// dispatcher from the credential; the handler applies the target rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetPasswordActor {
    /// The on-box owner daemon token (CLI / local Settings).
    OwnerToken,
    /// A live connect-user session — only an Owner-ROLE session reaches
    /// the handler (the dispatcher 403s Admin/Member).
    Session {
        username: String,
        role: connect_users::Role,
    },
}

/// The words a temporary password's refusals and restricted sign-in carry
/// (0.46.18): what the person does next, from the phone or the desktop.
pub const TEMPORARY_PASSWORD_HINT: &str = "This password is temporary. Sign in on the desktop and choose a new one, then pair from Settings → Network → Companion with a QR code.";

/// What a set-password that landed did, for its audit row (0.46.18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetPasswordFacts {
    /// The new password is temporary (chosen again at the next sign-in).
    pub must_change_password: bool,
    /// The target is the caller's own login.
    pub own_login: bool,
}

impl SetPasswordFacts {
    /// The audit row's `detail` (never a secret).
    pub fn audit_detail(&self) -> serde_json::Value {
        serde_json::json!({
            "mustChangePassword": self.must_change_password,
            "ownLogin": self.own_login,
        })
    }
}

/// [`set_password_reply`]'s answer and, when it landed, what it did.
pub struct SetPasswordReply {
    pub response: CliResponse,
    pub facts: Option<SetPasswordFacts>,
}

/// `POST /cli/users/set-password` `{username,password[,mustChangePassword]}`
/// → `{"success":true,"mustChangePassword":<bool>,"ownLogin":<bool>}`.
/// Revokes the target's live sessions server-side (set_password always
/// does; the flag adds the forced rotation on top).
///
/// Rules (R1, 0.46.18):
/// - target resolved via `can_act_on(actor_role, target_role)` → 403;
/// - the caller's OWN login (the owner token on one of the owner's linked
///   logins, `ownerAccounts`; a session on its own username) is a self
///   change: never temporary, whatever the body says. A session's own
///   reset ends that login's sessions too, the caller's included;
/// - anyone else's: `mustChangePassword` defaults `true` (a temporary
///   password); `false` lets them keep it.
pub fn handle_set_password_as(actor: &SetPasswordActor, body: &[u8]) -> CliResponse {
    set_password_reply(actor, body).response
}

/// [`handle_set_password_as`] with what it did (the dispatcher audits it).
pub fn set_password_reply(actor: &SetPasswordActor, body: &[u8]) -> SetPasswordReply {
    let refused = |response: CliResponse| SetPasswordReply { response, facts: None };
    let req: SetPasswordReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return refused(CliResponse::bad_request(format!("invalid JSON body: {e}"))),
    };
    let target = match connect_users::normalize_username(&req.username) {
        Ok(u) => u,
        Err(e) => return refused(CliResponse::bad_request(e)),
    };
    let (actor_role, own_login) = match actor {
        SetPasswordActor::OwnerToken => (connect_users::Role::Owner, is_owner_linked_login(&target)),
        SetPasswordActor::Session { username, role } => (*role, username == &target),
    };
    let Some(target_role) = connect_users::role_for_user(&target) else {
        return refused(CliResponse::bad_request(format!("user '{target}' not found")));
    };
    if !connect_users::can_act_on(actor_role, target_role) {
        return refused(CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({
                "error": format!(
                    "a {} may not reset the password of a {}",
                    actor_role.as_wire(),
                    target_role.as_wire()
                )
            })
            .to_string(),
        });
    }
    // 0.47.0: no confirm; `can_act_on` and the route floor
    // decide (an Admin never sets an Owner's password).
    let _ = &req.confirm_token;
    if let Err(e) = connect_users::set_password(&target, &req.password) {
        return refused(CliResponse::bad_request(e));
    }
    let must = !own_login && req.must_change_password.unwrap_or(true);
    if must {
        if let Err(e) = connect_users::set_must_change_password(&target, true) {
            return refused(CliResponse::bad_request(e));
        }
        // set_password already revoked; revoke again so the flag and the
        // revocation are never observed apart (belt + braces, idempotent).
        connect_users::revoke_user_sessions(&target);
    }
    SetPasswordReply {
        response: CliResponse::ok_json(
            serde_json::json!({ "success": true, "mustChangePassword": must, "ownLogin": own_login })
                .to_string(),
        ),
        facts: Some(SetPasswordFacts { must_change_password: must, own_login }),
    }
}

/// `POST /cli/users/unlock` `{username}` →
/// `{"ok":true,"username":"<key>","cleared":<bool>}`.
/// Removes the lock-map entry only. A missing entry is 200 `cleared: false`.
/// Does not create a user or write `password_hash` / `token_epoch`. A session
/// store failure is 500 (the entry is still there).
pub fn handle_unlock(body: &[u8]) -> CliResponse {
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let Some(username) = v
        .get("username")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return CliResponse::bad_request("missing username");
    };
    match connect_users::clear_lockout(username) {
        Ok((key, cleared)) => CliResponse::ok_json(
            serde_json::json!({
                "ok": true,
                "username": key,
                "cleared": cleared,
            })
            .to_string(),
        ),
        Err(e) => CliResponse::internal_error(e),
    }
}

/// `GET /cli/users/audit?tail=N` — the last N auth-audit records (L3).
/// `tail` is clamped to `1..=MAX_TAIL` (default 50); a non-numeric value
/// is a 400. Gate (owner token OR Owner-role session) lives in the
/// dispatcher.
pub fn handle_audit_tail(tail_param: Option<&str>) -> CliResponse {
    let requested = match tail_param.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => match s.parse::<usize>() {
            Ok(n) => Some(n),
            Err(_) => {
                return CliResponse::bad_request(format!(
                    "tail must be an integer 1..={} (got {s:?})",
                    k2_core::auth_audit::MAX_TAIL
                ))
            }
        },
    };
    let n = k2_core::auth_audit::clamp_tail(requested);
    match k2_core::auth_audit::tail(n) {
        Ok(events) => CliResponse::ok_json(
            serde_json::json!({
                "events": events,
                "tail": n,
                "path": k2_core::auth_audit::path().display().to_string(),
            })
            .to_string(),
        ),
        Err(e) => CliResponse::internal_error(e),
    }
}

#[derive(serde::Deserialize)]
struct SetDisabledReq {
    username: String,
    disabled: bool,
    /// 0.46.20, the owner token turning an Owner or Admin login back on: a
    /// token from this computer's own user check for `enable:<username>`.
    #[serde(default, rename = "confirmToken")]
    confirm_token: Option<String>,
}

/// `POST /cli/users/set-disabled` `{username,disabled}` →
/// `{"success":true}`. Disabling revokes live sessions.
///
/// Like `handle_remove`, `actor_role` enforces `can_act_on` so an Admin
/// cannot enable/disable an Owner-role user (403). (K2SO #629)
pub fn handle_set_disabled(actor_role: connect_users::Role, body: &[u8]) -> CliResponse {
    handle_set_disabled_as(actor_role, false, body)
}

/// [`handle_set_disabled`] knowing whether the caller is the owner token
/// (0.46.20): turning a disabled Owner or Admin login back on with it takes
/// this computer's own user check (`enable:<username>`).
pub fn handle_set_disabled_as(actor_role: connect_users::Role, by_owner_token: bool, body: &[u8]) -> CliResponse {
    let req: SetDisabledReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    if let Some(target_role) = connect_users::role_for_user(&req.username) {
        if !connect_users::can_act_on(actor_role, target_role) {
            return CliResponse::forbidden();
        }
        // 0.47.0: turning an Admin or Owner login back on takes no confirm;
        // `can_act_on` decides (an Admin never touches an Owner).
        let _ = (by_owner_token, &req.confirm_token);
    }
    // Turning off the last active Owner login is refused (in the write).
    match connect_users::set_disabled_keeping_an_owner(&req.username, req.disabled) {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) if connect_users::is_last_owner_err(&e) => last_owner_response(),
        Err(e) => CliResponse::bad_request(e),
    }
}

#[derive(serde::Deserialize)]
struct SetRoleReq {
    username: String,
    role: String,
    /// Optional: set or clear the login's fixed password with the role
    /// (M3, `k2 users set-role … --fixed-password`).
    #[serde(default, rename = "fixedPassword")]
    fixed_password: Option<bool>,
    /// The owner token making a login an owner: a token from this
    /// computer's own user check for `role:<username>` (else the check runs
    /// here).
    #[serde(default, rename = "confirmToken")]
    confirm_token: Option<String>,
}

/// `POST /cli/users/set-role` `{username, role}` → `{"success":true}`.
///
/// CHANGE-ROLES is OWNER-ONLY (the dispatcher gates this route to an
/// owner-token OR an Owner-role session via `can_change_roles`). The
/// `role` is one of `"owner" | "admin" | "member"`. The retired
/// `"viewer"` is a 400 carrying [`connect_users::VIEWER_ROLE_REMOVED`]
/// (`prd-remove-viewer-role-v1.md`).
///
/// Last-Owner guard: demoting the last active Owner login (enabled, not
/// locked out) is refused with `409 last_owner`, for every caller including
/// the owner token, which doesn't count as an Owner here (a machine
/// credential; on a hosted server no person may hold it). The rule is read
/// inside the store write (`connect_users::set_role_checked`).
pub fn handle_set_role(actor_role: connect_users::Role, by_owner_token: bool, body: &[u8]) -> CliResponse {
    handle_set_role_audited(actor_role, by_owner_token, body).0
}

/// [`handle_set_role`] plus `(target, from, to)` for the `set-role` audit
/// line (V7) when the role changed. `by_owner_token`: the caller is the
/// owner token (not a login's session), so making an owner takes this
/// computer's own user check ([`owner_login_gate`]).
pub fn handle_set_role_audited(
    actor_role: connect_users::Role,
    by_owner_token: bool,
    body: &[u8],
) -> (CliResponse, Option<(String, connect_users::Role, connect_users::Role)>) {
    let req: SetRoleReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return (CliResponse::bad_request(format!("invalid JSON body: {e}")), None),
    };
    let role = match connect_users::Role::parse_wire(&req.role) {
        Ok(r) => r,
        Err(e) => return (CliResponse::bad_request(e), None),
    };
    let Some(from) = connect_users::role_for_user(&req.username) else {
        return (CliResponse::bad_request(format!("user '{}' not found", req.username.trim())), None);
    };
    // Q1/V8 and 0.47.0: the Owner changes any role; an Admin makes a Member
    // or Voice & Chat only login Member, Voice & Chat only or Admin, never
    // an Owner, and never changes an Admin or an Owner. The role decides:
    // no confirm.
    if !connect_users::can_set_role(actor_role, from, role) {
        return (
            CliResponse {
                status: "403 Forbidden",
                content_type: "application/json",
                body: serde_json::json!({
                    "error": "role_change_not_allowed",
                    "message": ADMIN_ROLE_RULE,
                })
                .to_string(),
            },
            None,
        );
    }
    let _ = (by_owner_token, &req.confirm_token);
    if role == connect_users::Role::VoiceChat && is_owner_linked_login(&req.username) {
        return (
            CliResponse::bad_request(format!("'{}' is one of the owner's own logins; it can't be Voice & Chat only", req.username.trim())),
            None,
        );
    }
    // L9: the rule is checked again inside the store write, against the
    // role as it is there (a concurrent change can't slip past it).
    match connect_users::set_role_checked(actor_role, &req.username, role) {
        Ok(before) => {
            if let Some(fixed) = req.fixed_password {
                if let Err(e) = connect_users::set_fixed_password(&req.username, fixed) {
                    return (CliResponse::internal_error(format!("role set, but the fixed password could not be: {e}")), Some((req.username.trim().to_ascii_lowercase(), before, role)));
                }
            }
            (
                CliResponse::ok_json(
                    serde_json::json!({ "success": true, "from": before.as_wire(), "role": role.as_wire(), "live": connect_users::role_change_is_live(before, role), "fixedPassword": connect_users::is_fixed_password(&req.username) })
                        .to_string(),
                ),
                Some((req.username.trim().to_ascii_lowercase(), before, role)),
            )
        }
        Err(e) if connect_users::is_last_owner_err(&e) => (last_owner_response(), None),
        Err(e) if e.starts_with("role_change_not_allowed") => (
            CliResponse {
                status: "403 Forbidden",
                content_type: "application/json",
                body: serde_json::json!({ "error": "role_change_not_allowed", "message": e }).to_string(),
            },
            None,
        ),
        Err(e) => (CliResponse::bad_request(e), None),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSharesReq {
    username: String,
    #[serde(default)]
    agents: Vec<String>,
    #[serde(default)]
    gardens: Vec<String>,
    #[serde(default)]
    sources: Vec<String>,
    /// Share a non-demo agent anyway (the answer lists the warnings).
    #[serde(default)]
    force: bool,
}

/// `POST /cli/users/set-shares {username, agents: [address…], gardens: [id
/// or name…]}` → `{success, shares: {agents, gardens}}`: replace a Voice &
/// Chat only login's shares (Admin floor; `can_act_on` on the target). 400
/// `not_voice_chat` for any other role; 404 for an unknown agent or Garden
/// (nothing written).
pub fn handle_set_shares(actor_role: connect_users::Role, body: &[u8]) -> CliResponse {
    let req: SetSharesReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let Some(target) = connect_users::role_for_user(&req.username) else {
        return CliResponse::bad_request(format!("user '{}' not found", req.username.trim()));
    };
    if !connect_users::can_act_on(actor_role, target) {
        return CliResponse::forbidden();
    }
    if target != connect_users::Role::VoiceChat {
        return CliResponse {
            status: "400 Bad Request",
            content_type: "application/json",
            body: serde_json::json!({
                "error": "not_voice_chat",
                "message": format!("'{}' is {}; shares are only for a Voice & Chat only login", req.username.trim(), target.as_wire()),
            })
            .to_string(),
        };
    }
    let mut shares = match crate::shared_routes::resolve_shares(&req.agents, &req.gardens, &req.sources) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let warnings = match crate::shared_routes::demo_agent_check(&mut shares, req.force) {
        Ok(w) => w,
        Err(r) => return r,
    };
    match connect_users::set_shares(&req.username, shares) {
        Ok(s) => {
            let mut body = serde_json::json!({ "success": true, "shares": crate::shared_routes::shares_view(&s), "warnings": warnings });
            // M1: a shared agent's context is shared by every login.
            if let Some(n) = crate::shared_routes::shared_context_notice(&s) {
                body["notice"] = serde_json::json!(n);
            }
            CliResponse::ok_json(body.to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

#[derive(serde::Deserialize)]
struct SetCanCloneReq {
    username: String,
    #[serde(rename = "canClone")]
    can_clone: bool,
}

/// `POST /cli/users/set-can-clone` `{username, canClone}` →
/// `{"success":true}` (prd-clone-carries-threads-and-vault-v1 §7.1, CL23).
///
/// Owner-only: the dispatcher gates it like set-role (owner token or an
/// Owner-role login). An Owner-role account always may clone, so turning
/// it off for one is a 400 with that reason rather than a silent no-op.
pub fn handle_set_can_clone(body: &[u8]) -> CliResponse {
    let req: SetCanCloneReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    if connect_users::role_for_user(&req.username) == Some(connect_users::Role::Owner) && !req.can_clone {
        return CliResponse::bad_request(format!(
            "'{}' is an Owner: Owners can always clone (change the role first)",
            req.username
        ));
    }
    match connect_users::set_can_clone(&req.username, req.can_clone) {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) => CliResponse::bad_request(e),
    }
}

/// `GET /cli/users/policy` → `{minLength, requireSpecial, requireNumber,
/// requireUppercase}` (camelCase). AUTHORIZED (owner OR connect-user
/// session) so the self-service portal can read the active requirements.
pub fn handle_get_policy() -> CliResponse {
    let p = connect_users::get_policy();
    CliResponse::ok_json(
        serde_json::json!({
            "minLength": p.min_length,
            "requireSpecial": p.require_special,
            "requireNumber": p.require_number,
            "requireUppercase": p.require_uppercase,
        })
        .to_string(),
    )
}

#[derive(serde::Deserialize)]
struct PolicyReq {
    #[serde(rename = "minLength")]
    min_length: usize,
    #[serde(rename = "requireSpecial")]
    require_special: bool,
    #[serde(rename = "requireNumber")]
    require_number: bool,
    #[serde(rename = "requireUppercase")]
    require_uppercase: bool,
}

/// `POST /cli/users/policy` `{minLength, requireSpecial, requireNumber,
/// requireUppercase}` → `{"success":true}`. OWNER-ONLY (gated by
/// require_owner at the dispatcher). `min_length` is clamped to a sane band
/// by `connect_users::set_policy`.
pub fn handle_set_policy(body: &[u8]) -> CliResponse {
    let req: PolicyReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let policy = connect_users::PasswordPolicy {
        min_length: req.min_length,
        require_special: req.require_special,
        require_number: req.require_number,
        require_uppercase: req.require_uppercase,
    };
    match connect_users::set_policy(policy) {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) => CliResponse::bad_request(e),
    }
}

#[derive(serde::Deserialize)]
struct LoginReq {
    username: String,
    password: String,
    /// Hosted web client (PRD §2.3): when `true`, the dispatcher also
    /// emits `Set-Cookie: k2_session=<token>; …` on success. Equivalent
    /// signal: request header `X-K2-Client: web`. Optional; default false
    /// so CLI/desktop login JSON is unchanged.
    #[serde(default)]
    #[allow(dead_code)] // read by the dispatcher from the raw body JSON
    web: bool,
    /// 0.46.20: the brand id of the app that sends the login (every app
    /// from 0.46.20 says it). Absent on older clients. Decides nothing
    /// unless the login came through the sign-in edge
    /// (`cross_brand_clients::login_gate`).
    #[serde(default)]
    app: Option<String>,
    /// 0.47.1 (login-as-device-v1): `{id, name}` makes this sign-in a device
    /// session, as a pairing code's redeem would. Kept raw so a malformed
    /// one is a 400 (never the generic 401 a malformed body gets).
    #[serde(default)]
    device: Option<serde_json::Value>,
}

/// The phone a device login names, checked (0.47.1, login-as-device-v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginDeviceField {
    pub id: String,
    pub name: String,
}

/// `device` from a login body: absent or `null` = `Ok(None)` (today's
/// login). `id`: 1 to 128 of `[A-Za-z0-9._:-]` (pairing's rule); `name`: a
/// string of at most 80 characters once trimmed, cleaned of control and
/// bidi characters (pairing's F7 rule; empty or absent = `Phone`). `Err` is
/// the 400's text.
pub fn parse_login_device(v: Option<&serde_json::Value>) -> Result<Option<LoginDeviceField>, String> {
    let Some(v) = v.filter(|v| !v.is_null()) else { return Ok(None) };
    let Some(o) = v.as_object() else {
        return Err("device must be an object {id, name}".to_string());
    };
    let name = match o.get("name") {
        None | Some(serde_json::Value::Null) => "",
        Some(serde_json::Value::String(s)) => s.trim(),
        Some(_) => return Err("device.name must be a string".to_string()),
    };
    let max = k2_core::connect_device_pairing::MAX_NAME_CHARS;
    if name.chars().count() > max {
        return Err(format!("device.name must be at most {max} characters"));
    }
    let id = match o.get("id") {
        Some(serde_json::Value::String(s)) => s.trim(),
        Some(serde_json::Value::Null) | None => "",
        Some(_) => return Err("device.id must be a string".to_string()),
    };
    let max_id = k2_core::skin::app_login::MAX_DEVICE_ID_LEN;
    if id.is_empty() || id.len() > max_id {
        return Err(format!("device.id must be 1 to {max_id} characters"));
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-')) {
        return Err("device.id may contain only letters, digits, '.', '_', ':' and '-'".to_string());
    }
    Ok(Some(LoginDeviceField { id: id.to_string(), name: k2_core::connect_device_pairing::clean_device_name(name) }))
}

/// 400 for a bad `device` on a login (before any password check).
fn bad_login_device(e: &str) -> CliResponse {
    crate::connect_device_routes::refusal("400 Bad Request", "usage", &format!("{e}: send device {{id, name}} with id 1 to 128 of letters, digits, '.', '_', ':' or '-' and a name of at most 80 characters"))
}

/// Generic 401 for a failed login. Deliberately does NOT distinguish
/// "no such user" from "wrong password" — no user enumeration.
fn login_failed() -> CliResponse {
    CliResponse {
        status: "401 Unauthorized",
        content_type: "application/json",
        body: r#"{"error":"invalid username or password"}"#.to_string(),
    }
}

/// `POST /cli/auth/login` `{username,password[,web]}` (PUBLIC — no token gate).
///
/// On success: `200 {token, username, expiresAt, mustChangePassword}`.
/// `mustChangePassword` (K2 Cloud S1) is an ALWAYS-PRESENT boolean —
/// `true` means the just-issued session is restricted to whoami /
/// change-password / logout until the password is rotated. On any
/// failure (bad body, unknown user, wrong password, disabled account):
/// a generic `401 {"error":"invalid username or password"}`. A login that
/// is locked for this client (0.46.20, [`k2_core::signin_guard`]), and the
/// wrong password that locks it, answer `423 Locked` with
/// `{"error":"Too many tries. Try again in N minutes.","code":"signin_locked","retryAfterSecs":N}`
/// (the dispatcher adds `Retry-After`), the same for a name with no login.
///
/// Optional body field `web: true` (or header `X-K2-Client: web`) asks
/// the dispatcher to also set the HttpOnly `k2_session` cookie — same
/// connect-users session token as the JSON `token` field; never the
/// owner daemon token. See PRD hosted-web-client §2.3 / §9.2.
///
/// 0.47.1 (login-as-device-v1): with `device: {id, name}` the login mints a
/// phone's device session instead (the pair redeem's rules and answer
/// shape; never a cookie). Without it, the answer is byte-identical.
///
/// The dispatcher adds a small fixed delay before returning THIS response
/// when it's a 401, to blunt online brute force (richer rate-limiting is
/// deferred). `connect_users::verify` already runs constant-ish argon2
/// work to blunt user-enumeration timing.
#[cfg_attr(not(test), allow(dead_code))]
pub fn handle_login(body: &[u8]) -> CliResponse {
    handle_login_audited(body).response
}

/// [`handle_login`] plus what the audit trail needs: the username AS
/// SUBMITTED (trimmed/capped by the audit writer) and the outcome token
/// (`ok` | `bad_creds` | `locked`). A `locked` reply (and the `bad_creds`
/// that set the lock) is the 423 above; every other failure the generic
/// 401.
pub struct LoginReply {
    pub response: CliResponse,
    pub user: String,
    pub outcome: &'static str,
}

/// The username a (possibly malformed) login body claimed, for the audit
/// record. Empty when the body is not parseable JSON with a `username`.
pub fn login_body_username(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("username").and_then(|u| u.as_str()).map(str::to_string))
        .unwrap_or_default()
}

pub fn handle_login_audited(body: &[u8]) -> LoginReply {
    handle_login_from(body, None, None)
}

/// [`handle_login_audited`] with the client's vouched address (the
/// throttle's own key: the lockout counts per login and address) and the
/// login this client's known-device cookie proves (`known_for`).
pub fn handle_login_from(body: &[u8], ip: Option<&str>, known_for: Option<&str>) -> LoginReply {
    handle_login_via(body, ip, known_for, false)
}

/// [`handle_login_from`] for a login that came through the sign-in edge
/// (`via_edge`: it carried a valid edge signature), where another brand's
/// app is let in only while "Let other brands' apps sign in here" is on
/// (`cross_brand_clients`), and its session is marked. One login path for
/// both: the other-brand gate answers first, before any password check,
/// and its refusal is not a wrong password (it never counts toward the
/// sign-in lockout); the dispatcher's per-address throttle, which runs
/// before this, counts it like any login. A login the gate lets through
/// meets the lockout exactly as any other.
pub fn handle_login_via(body: &[u8], ip: Option<&str>, known_for: Option<&str>, via_edge: bool) -> LoginReply {
    handle_login_full(body, ip, known_for, via_edge, false, "local")
}

/// [`handle_login_via`] with the ingress the request came in on (`edge`,
/// `tunnel`, `lan`, `loopback`): with two-step sign-in on
/// ([`crate::connect_mfa`], 0.47.2 M1, dark) a login with an authenticator
/// gets `{mfaRequired, mfaToken}` instead of a session, and the token is
/// good only on the same ingress. The order is fixed: password, then the
/// second step, then the session (restricted when the password must
/// change).
pub fn handle_login_at(body: &[u8], ip: Option<&str>, known_for: Option<&str>, via_edge: bool, ingress: &str) -> LoginReply {
    handle_login_full(body, ip, known_for, via_edge, false, ingress)
}

/// [`handle_login_at`] that also knows whether the request is shaped like
/// a browser page's (`browser_shaped`: an `Origin` other than the Tauri
/// webview's, or `Sec-Fetch-*` with no `Origin`; the edge's own markers
/// are not). Only a login with `device` (0.47.1, login-as-device-v1) reads it:
/// like a pairing code's redeem (F5), it is refused from a browser page.
/// A login that owes the second step (M1) gets `mfaRequired` whether or
/// not it names a device: no device session is minted before the second
/// step, and the verify answers with an ordinary session.
pub fn handle_login_full(body: &[u8], ip: Option<&str>, known_for: Option<&str>, via_edge: bool, browser_shaped: bool, ingress: &str) -> LoginReply {
    let req: LoginReq = match serde_json::from_slice(body) {
        // A malformed body is an auth failure, not a 400 — don't help an
        // attacker probe the parser separately from the credential check.
        Ok(r) => r,
        Err(_) => {
            return LoginReply {
                response: login_failed(),
                user: login_body_username(body),
                outcome: "bad_creds",
            }
        }
    };
    // 0.47.1 (login-as-device-v1): a bad `device` is a 400 and a browser page's
    // device login a 403, both before any password check (neither counts
    // toward the lockout; the dispatcher's throttle already counted it).
    let device = match parse_login_device(req.device.as_ref()) {
        Ok(d) => d,
        Err(e) => return LoginReply { response: bad_login_device(&e), user: req.username, outcome: "rejected" },
    };
    if device.is_some() && browser_shaped {
        return LoginReply {
            response: crate::connect_device_routes::refusal(
                "403 Forbidden",
                "device_pairing_not_from_browser",
                "a phone's device sign-in is made by the Companion app, not a web page: sign in without device, or from the app",
            ),
            user: req.username,
            outcome: "rejected",
        };
    }
    // Route every credential check through the brute-force lockout gate
    // (k2_core::signin_guard: 5 wrong tries per login and address in 15
    // minutes, 20 per login from anywhere, 30 per address). A name with
    // no login counts and locks exactly like a real one, so neither the
    // 401 nor the 423 says whether an account exists.
    // 0.46.6: a reserved name (`owner`, `agent`) never signs in; say why
    // (the names are public, so this tells nobody anything about accounts).
    if connect_users::is_reserved_username(&req.username) {
        return LoginReply {
            response: CliResponse {
                status: "403 Forbidden",
                content_type: "application/json",
                body: serde_json::json!({ "error": {
                    "code": "reserved_name",
                    "hint": concat!("this username is one ", product_name!(), " uses for the server's owner and its agents, so it can't sign in. If you are the server's owner, use the ", product_name!(), " app on the server itself; anyone else, ask the owner for a login with another username"),
                } })
                .to_string(),
            },
            user: req.username,
            outcome: "reserved_name",
        };
    }
    // 0.46.20: the other-brand gate first, before any password check. Its
    // refusal is no wrong try (the lockout's counters don't move, and a
    // locked-out device gets this answer, which says nothing about the
    // lock); the dispatcher's per-address throttle already counted the
    // attempt. A login it lets through meets the lockout like any other.
    let gate = crate::cross_brand_clients::login_gate(
        req.app.as_deref(),
        via_edge,
        k2_core::app_settings::load().cross_brand_clients,
    );
    if gate == crate::cross_brand_clients::LoginGate::Refused {
        return LoginReply { response: crate::cross_brand_clients::refused_response(), user: req.username, outcome: "other_app_off" };
    }
    let checked = connect_users::check_signin(&req.username, &req.password, ip, known_for);
    match (checked.outcome, checked.retry_after_secs) {
        (connect_users::LoginOutcome::Ok, _) => {}
        (connect_users::LoginOutcome::BadCreds, None) => {
            return LoginReply {
                response: login_failed(),
                user: req.username,
                outcome: "bad_creds",
            }
        }
        // The wrong password that set the lock is answered with the lock.
        (connect_users::LoginOutcome::BadCreds, Some(secs)) => {
            return LoginReply {
                response: crate::signin_lock::connect_locked(secs),
                user: req.username,
                outcome: "bad_creds",
            }
        }
        (connect_users::LoginOutcome::LockedOut, secs) => {
            return LoginReply {
                response: crate::signin_lock::connect_locked(secs.unwrap_or(k2_core::signin_guard::LOCK_SECS)),
                user: req.username,
                outcome: "locked",
            }
        }
    }
    // verify() lowercases internally; issue the session under the
    // canonical username so whoami/echo is stable.
    let username = connect_users::normalize_username(&req.username)
        .unwrap_or_else(|_| req.username.to_ascii_lowercase());
    let other = match &gate {
        crate::cross_brand_clients::LoginGate::Other(brand) => Some(brand.as_str()),
        _ => None,
    };
    if let Some(r) = crate::connect_mfa::login_second_step(&username, other, ingress, k2_core::signin_guard::now_secs()) {
        let outcome = if r.status.starts_with("200") { "mfa_required" } else { "mfa_unavailable" };
        return LoginReply { response: r, user: req.username, outcome };
    }
    if let Some(device) = device {
        return LoginReply { response: device_login_response(&username, &device, other), user: req.username, outcome: "ok" };
    }
    LoginReply { response: signed_in_reply(&username, other), user: req.username, outcome: "ok" }
}

/// The answer to a finished sign-in (the password, and the second step
/// when one is owed): a new session for `username` and
/// `{token, username, expiresAt, mustChangePassword[, hint]}`.
pub fn signed_in_reply(username: &str, other: Option<&str>) -> CliResponse {
    let username = username.to_string();
    let token = connect_users::create_session_for(&username, other);
    // Read the canonical TTL from core (not a duplicated route constant)
    // so the wire `expiresAt` can't drift from the persisted record's
    // `expires_at`.
    let expires_at = (chrono::Utc::now()
        + chrono::Duration::days(connect_users::session_ttl_days()))
    .to_rfc3339();
    let must_change = connect_users::must_change_password(&username);
    let mut body = serde_json::json!({
        "token": token,
        "username": username,
        "expiresAt": expires_at,
        // K2 Cloud S1: always-present boolean so clients can branch
        // without feature-detecting field absence.
        "mustChangePassword": must_change,
    });
    // 0.46.18: a temporary password's restricted session says what to do.
    if must_change {
        body["hint"] = serde_json::Value::String(TEMPORARY_PASSWORD_HINT.to_string());
    }
    CliResponse::ok_json(body.to_string())
}

/// 0.47.1 (login-as-device-v1): mint the device session for a login whose
/// password just checked out, and answer in the pair redeem's shape
/// (`connect_device_routes::handle_pair`). A login that must change its
/// password gets its device session anyway, restricted like today's login
/// session (`session_password_gate`), with `mustChangePassword: true` and
/// the same `hint`; the change ends it (`password_changed`), and the phone
/// signs in again. A store write failure is a 500: a phone credential that
/// would not survive a restart is not handed out.
fn device_login_response(username: &str, device: &LoginDeviceField, other_app: Option<&str>) -> CliResponse {
    let made = match connect_users::create_login_device_session(username, &device.id, &device.name, other_app) {
        Ok(m) => m,
        Err(e) => return CliResponse::internal_error(e),
    };
    let now = chrono::Utc::now();
    let role = connect_users::role_for_user(&made.username).map(|r| r.as_wire()).unwrap_or("member");
    let must_change = connect_users::must_change_password(&made.username);
    let mut body = serde_json::json!({
        "ok": true,
        "token": made.token,
        "username": made.username,
        "role": role,
        "expiresAt": (now + chrono::Duration::days(connect_users::DEVICE_SESSION_TTL_DAYS)).to_rfc3339(),
        "maxExpiresAt": (now + chrono::Duration::days(connect_users::DEVICE_SESSION_MAX_DAYS)).to_rfc3339(),
        "slidingDays": connect_users::DEVICE_SESSION_TTL_DAYS,
        "maxDays": connect_users::DEVICE_SESSION_MAX_DAYS,
        "mustChangePassword": must_change,
        "device": { "sessionId": made.session_id, "id": device.id, "name": device.name },
    });
    if must_change {
        body["hint"] = serde_json::Value::String(TEMPORARY_PASSWORD_HINT.to_string());
    }
    CliResponse::ok_json(body.to_string())
}

/// Render the self-service account HTML page. Self-contained: inline CSS
/// + vanilla JS, NO build step, NO external assets. Served same-origin so
/// `fetch('/cli/auth/login')` + `fetch('/cli/auth/change-password')` hit
/// THIS daemon at `https://<sub>.k2.dev`.
///
/// The `<sub>` in the heading is the configured tunnel subdomain (read
/// from `k2_core::tunnel::config::load().subdomain`), falling back to
/// "this server" when unset/unreadable.
pub fn account_page_html() -> String {
    let sub = k2_core::tunnel::config::load()
        .ok()
        .map(|c| c.subdomain)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "this server".to_string());
    // Escape the subdomain for safe HTML text interpolation (it's a
    // validated label, but belt-and-suspenders).
    let sub = sub
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{PRODUCT_NAME} account</title>
<style>
  :root {{ color-scheme: dark; }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0; min-height: 100vh; display: grid; place-items: center;
    font: 15px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    background: #0d1117; color: #e6edf3;
  }}
  .card {{
    width: min(380px, calc(100vw - 32px));
    background: #161b22; border: 1px solid #30363d; border-radius: 12px;
    padding: 28px 26px; box-shadow: 0 10px 40px rgba(0,0,0,.5);
  }}
  h1 {{ font-size: 17px; font-weight: 600; margin: 0 0 4px; }}
  .sub {{ color: #8b949e; font-size: 13px; margin: 0 0 20px; }}
  label {{ display: block; font-size: 12px; color: #8b949e; margin: 14px 0 5px; }}
  input {{
    width: 100%; padding: 9px 11px; border-radius: 7px;
    border: 1px solid #30363d; background: #0d1117; color: #e6edf3; font-size: 14px;
  }}
  input:focus {{ outline: none; border-color: #1f6feb; box-shadow: 0 0 0 3px rgba(31,111,235,.3); }}
  button {{
    width: 100%; margin-top: 20px; padding: 10px; border: 0; border-radius: 7px;
    background: #238636; color: #fff; font-size: 14px; font-weight: 600; cursor: pointer;
  }}
  button:hover {{ background: #2ea043; }}
  button:disabled {{ opacity: .6; cursor: default; }}
  .msg {{ margin-top: 14px; font-size: 13px; min-height: 18px; }}
  .msg.err {{ color: #f85149; }}
  .msg.ok {{ color: #3fb950; }}
  .hint {{ margin-top: 5px; font-size: 11px; color: #8b949e; min-height: 14px; }}
  .hidden {{ display: none; }}
</style>
</head>
<body>
  <div class="card">
    <h1 id="heading">Log in to manage your account for <code>{sub}</code></h1>
    <p class="sub" id="loginSub">Enter your {LOGIN_NAME} credentials.</p>

    <form id="loginForm">
      <label for="u">Username</label>
      <input id="u" name="username" autocomplete="username" autocapitalize="none" autocorrect="off" required>
      <label for="p">Password</label>
      <input id="p" name="password" type="password" autocomplete="current-password" required>
      <button type="submit" id="loginBtn">Log in</button>
      <div class="msg err" id="loginMsg"></div>
    </form>

    <form id="changeForm" class="hidden">
      <p class="sub" id="who"></p>
      <label for="cp">Current password</label>
      <input id="cp" type="password" autocomplete="current-password" required>
      <label for="np">New password</label>
      <input id="np" type="password" autocomplete="new-password" minlength="8" required>
      <div class="hint" id="pwHint"></div>
      <label for="np2">Confirm new password</label>
      <input id="np2" type="password" autocomplete="new-password" minlength="8" required>
      <button type="submit" id="changeBtn">Change password</button>
      <div class="msg" id="changeMsg"></div>
    </form>
  </div>

<script>
  // Session token lives only in memory (JS var), never localStorage.
  let token = null;
  // Active password policy (K2SO #620), fetched after login. Default
  // mirrors the server's permissive default until the fetch resolves.
  let policy = {{ minLength: 8, requireSpecial: false, requireNumber: false, requireUppercase: false }};

  const loginForm = document.getElementById('loginForm');
  const changeForm = document.getElementById('changeForm');
  const loginMsg = document.getElementById('loginMsg');
  const changeMsg = document.getElementById('changeMsg');
  const heading = document.getElementById('heading');
  const loginSub = document.getElementById('loginSub');
  // Capture the subdomain from the heading's <code> (already escaped server-side).
  const SUB = (heading.querySelector('code') || {{ textContent: 'this server' }}).textContent;
  function showLoggedIn() {{
    heading.textContent = 'Manage your account for ' + SUB;
    if (loginSub) loginSub.classList.add('hidden');
  }}
  function showLoggedOut() {{
    heading.textContent = 'Log in to manage your account for ' + SUB;
    if (loginSub) loginSub.classList.remove('hidden');
  }}

  const pwHint = document.getElementById('pwHint');
  // Render the active requirements as a compact hint — only the active
  // rules are listed.
  function renderHint() {{
    const parts = ['At least ' + policy.minLength + ' chars'];
    if (policy.requireSpecial) parts.push('special char');
    if (policy.requireNumber) parts.push('number');
    if (policy.requireUppercase) parts.push('uppercase');
    pwHint.textContent = parts.join(' · ');
  }}
  // Client-side validation mirroring the server (UX only — the server
  // still enforces and a 400 surfaces). Returns null when OK, else the
  // first unmet-requirement message.
  function validatePw(pw) {{
    if (pw.length < policy.minLength) return 'Password must be at least ' + policy.minLength + ' characters.';
    if (policy.requireSpecial && !/[^A-Za-z0-9]/.test(pw)) return 'Password must include a special character.';
    if (policy.requireNumber && !/[0-9]/.test(pw)) return 'Password must include a number.';
    if (policy.requireUppercase && !/[A-Z]/.test(pw)) return 'Password must include an uppercase letter.';
    return null;
  }}
  async function loadPolicy() {{
    try {{
      const res = await fetch('/cli/users/policy?token=' + encodeURIComponent(token));
      if (res.ok) {{
        const p = await res.json();
        policy = {{
          minLength: p.minLength || 8,
          requireSpecial: !!p.requireSpecial,
          requireNumber: !!p.requireNumber,
          requireUppercase: !!p.requireUppercase,
        }};
      }}
    }} catch (_) {{ /* keep default */ }}
    renderHint();
  }}

  loginForm.addEventListener('submit', async (e) => {{
    e.preventDefault();
    loginMsg.textContent = '';
    const btn = document.getElementById('loginBtn');
    btn.disabled = true;
    try {{
      const res = await fetch('/cli/auth/login', {{
        method: 'POST',
        headers: {{ 'Content-Type': 'application/json' }},
        body: JSON.stringify({{
          username: document.getElementById('u').value,
          password: document.getElementById('p').value,
        }}),
      }});
      if (res.status === 423 || res.status === 429) {{
        // Too many wrong passwords from here: how long to wait.
        const secs = Number(res.headers.get('Retry-After'));
        const mins = secs > 0 ? Math.max(1, Math.ceil(secs / 60)) : 0;
        loginMsg.textContent = mins
          ? 'Too many tries. Try again in ' + mins + (mins === 1 ? ' minute.' : ' minutes.')
          : 'Too many tries. Try again in a few minutes.';
        return;
      }}
      if (!res.ok) {{
        loginMsg.textContent = 'Invalid username or password.';
        return;
      }}
      const data = await res.json();
      token = data.token;
      document.getElementById('who').textContent = 'Signed in as ' + (data.username || '');
      showLoggedIn();
      loginForm.classList.add('hidden');
      changeForm.classList.remove('hidden');
      // Fetch + render the active password requirements before the user
      // types a new password.
      void loadPolicy();
      document.getElementById('cp').focus();
    }} catch (_) {{
      loginMsg.textContent = 'Network error. Try again.';
    }} finally {{
      btn.disabled = false;
    }}
  }});

  changeForm.addEventListener('submit', async (e) => {{
    e.preventDefault();
    changeMsg.className = 'msg';
    changeMsg.textContent = '';
    const np = document.getElementById('np').value;
    const np2 = document.getElementById('np2').value;
    if (np !== np2) {{
      changeMsg.className = 'msg err';
      changeMsg.textContent = 'New passwords do not match.';
      return;
    }}
    const pwErr = validatePw(np);
    if (pwErr) {{
      changeMsg.className = 'msg err';
      changeMsg.textContent = pwErr;
      return;
    }}
    const btn = document.getElementById('changeBtn');
    btn.disabled = true;
    try {{
      const res = await fetch('/cli/auth/change-password?token=' + encodeURIComponent(token), {{
        method: 'POST',
        headers: {{ 'Content-Type': 'application/json' }},
        body: JSON.stringify({{ currentPassword: document.getElementById('cp').value, newPassword: np }}),
      }});
      if (res.ok) {{
        changeMsg.className = 'msg ok';
        changeMsg.textContent = 'Password changed. Please log in again.';
        // All sessions (including this one) are revoked server-side.
        token = null;
        setTimeout(() => {{
          changeForm.reset();
          changeForm.classList.add('hidden');
          loginForm.reset();
          loginForm.classList.remove('hidden');
          showLoggedOut();
          loginMsg.textContent = '';
        }}, 1800);
      }} else if (res.status === 400) {{
        changeMsg.className = 'msg err';
        // Server returns the active policy's first unmet requirement.
        let m = 'New password does not meet the requirements.';
        try {{ const d = await res.json(); if (d && d.error) m = d.error; }} catch (_) {{}}
        changeMsg.textContent = m;
      }} else {{
        changeMsg.className = 'msg err';
        changeMsg.textContent = 'Current password incorrect, or too many attempts. Try again later.';
      }}
    }} catch (_) {{
      changeMsg.className = 'msg err';
      changeMsg.textContent = 'Network error. Try again.';
    }} finally {{
      btn.disabled = false;
    }}
  }});
</script>
</body>
</html>"##,
        sub = sub
    )
}

/// `/account` on the tunnel of a box whose brand isn't ours and that has
/// no app (sign-in) edge, in `edge` sign-in mode: a sign-in there needs an
/// edge attestation it can't get, so instead of a password form that
/// always fails, the page says to sign in from the app. No script, no
/// form, nothing from the request.
pub fn use_the_app_page_html() -> String {
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{PRODUCT_NAME}</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{
    margin: 0; min-height: 100vh; display: grid; place-items: center;
    font: 15px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    background: #0d1117; color: #e6edf3;
  }}
  .card {{
    width: min(380px, calc(100vw - 32px));
    background: #161b22; border: 1px solid #30363d; border-radius: 12px;
    padding: 28px 26px;
  }}
  h1 {{ font-size: 17px; font-weight: 600; margin: 0 0 8px; }}
  p {{ color: #8b949e; font-size: 14px; margin: 0; }}
</style>
</head>
<body>
  <div class="card">
    <h1>Use the {PRODUCT_NAME} app to sign in</h1>
    <p>This server doesn't take sign-ins on the web. Open the {PRODUCT_NAME} app on your computer or phone and sign in to this server there.</p>
  </div>
</body>
</html>"##
    )
}

#[derive(serde::Deserialize)]
struct ChangePasswordReq {
    #[serde(rename = "currentPassword")]
    current_password: String,
    #[serde(rename = "newPassword")]
    new_password: String,
}

/// `POST /cli/auth/change-password` `{currentPassword,newPassword}`.
///
/// Authorized as the CONNECT-USER (their session token, resolved to a
/// `username` by the dispatcher via `validate_session`, or a live
/// change-password ticket for a login that must change its password,
/// `k2_core::connect_password_ticket`). The OWNER (daemon token, no
/// session → no username) cannot use this route — it's for connect-users
/// changing their OWN password. The dispatcher passes `Some(username)`
/// only for a live session or ticket; `None` → 401 `unauthorized`.
///
/// Flow (in `connect_users::change_password`): verify `currentPassword`
/// THROUGH the same brute-force lockout gate as login, refuse the current
/// password as the new one, check the policy, then re-hash + revoke ALL
/// the user's sessions (forced re-login everywhere). Answers (K2
/// Companion 2026-11-17: distinct codes, safe because the caller already
/// holds this login's live session or ticket):
/// - 200 `{"success":true}`;
/// - 401 `{"error":"unauthorized"}`: no live session or ticket;
/// - 401 `{"error":"current_password_wrong","message"}`;
/// - 423 `{"error":"locked","retryAfterSecs":N}` (plus `Retry-After`), the
///   S24 App sign-in shape: locked before this try or by this wrong guess;
/// - 400 `{"error":"password_unchanged","message"}`: the new password is
///   the current (temporary) one, as the App door answers;
/// - 400 `{"error":"<first unmet policy rule>"}`; 403 `password_fixed`.
pub fn handle_change_password(username: Option<String>, body: &[u8]) -> CliResponse {
    // No session-resolved username → not a connect-user (owner or bad
    // token). Generic 401; don't hint that the route exists for others.
    let username = match username {
        Some(u) => u,
        None => {
            return CliResponse {
                status: "401 Unauthorized",
                content_type: "application/json",
                body: r#"{"error":"unauthorized"}"#.to_string(),
            }
        }
    };
    let req: ChangePasswordReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(_) => {
            return CliResponse {
                status: "400 Bad Request",
                content_type: "application/json",
                body: r#"{"error":"invalid request"}"#.to_string(),
            }
        }
    };
    match connect_users::change_password(&username, &req.current_password, &req.new_password) {
        connect_users::ChangePasswordOutcome::Ok => {
            CliResponse::ok_json(r#"{"success":true}"#.to_string())
        }
        connect_users::ChangePasswordOutcome::WeakNew(msg) => CliResponse {
            status: "400 Bad Request",
            content_type: "application/json",
            body: serde_json::json!({ "error": msg }).to_string(),
        },
        connect_users::ChangePasswordOutcome::Fixed => CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({
                "error": "password_fixed",
                "message": "This login's password is fixed: only the server's owner or an Admin changes it.",
            })
            .to_string(),
        },
        connect_users::ChangePasswordOutcome::BadCurrent => CliResponse {
            status: "401 Unauthorized",
            content_type: "application/json",
            body: serde_json::json!({
                "error": CHANGE_PASSWORD_CURRENT_WRONG,
                "message": "The current password is wrong.",
            })
            .to_string(),
        },
        connect_users::ChangePasswordOutcome::Locked { retry_after_secs } => CliResponse {
            status: "423 Locked",
            content_type: "application/json",
            body: serde_json::json!({
                "error": crate::skin_routes::LOGIN_LOCKED_ERROR,
                "retryAfterSecs": retry_after_secs,
            })
            .to_string(),
        },
        connect_users::ChangePasswordOutcome::Unchanged => CliResponse {
            status: "400 Bad Request",
            content_type: "application/json",
            body: serde_json::json!({
                "error": crate::skin_routes::PASSWORD_UNCHANGED,
                "message": "Choose a new password, not the current (temporary) one.",
            })
            .to_string(),
        },
    }
}

/// `/cli/auth/change-password`: the current password was wrong (401; the
/// caller holds this login's live session or ticket).
pub const CHANGE_PASSWORD_CURRENT_WRONG: &str = "current_password_wrong";

/// The audit outcome for a `/cli/auth/change-password` answer.
pub fn change_password_audit_outcome(r: &CliResponse) -> &'static str {
    let code = serde_json::from_str::<serde_json::Value>(&r.body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
        .unwrap_or_default();
    if r.status.starts_with("200") {
        "ok"
    } else if r.status.starts_with("423") {
        "locked"
    } else if r.status.starts_with("401") && code == CHANGE_PASSWORD_CURRENT_WRONG {
        "bad_current"
    } else if r.status.starts_with("401") {
        "unauthorized"
    } else if r.status.starts_with("400") && code == crate::skin_routes::PASSWORD_UNCHANGED {
        "unchanged"
    } else if r.status.starts_with("400") {
        "rejected"
    } else {
        "error"
    }
}

/// `POST /cli/auth/logout` (authorized by the caller's OWN session token).
///
/// Deletes the caller's persisted session record — a per-device logout.
/// The token is the caller's credential (passed in as `token` — from
/// `?token=`, Bearer, or `k2_session` cookie after effective_auth_query);
/// the OWNER token has no session record so logout is a no-op
/// `{"success":true}` for it (idempotent). "Log out EVERYWHERE" is a
/// different gesture (an epoch bump via change-password / disable), not
/// this route.
///
/// Always returns `{"success":true}` — whether or not a record was found —
/// so a logged-out/expired token can't be probed for existence. (K2 Connect
/// #4.) The dispatcher additionally clears the `k2_session` cookie
/// (`Max-Age=0`) on every logout response for the hosted web path.
#[cfg_attr(not(test), allow(dead_code))]
pub fn handle_logout(token: &str) -> CliResponse {
    handle_logout_with_user(token).0
}

/// [`handle_logout`] plus the username whose record was actually removed
/// (`None` for an unknown/expired token) — for the audit trail only; the
/// wire response is the same idempotent success either way.
pub fn handle_logout_with_user(token: &str) -> (CliResponse, Option<String>) {
    // Deleting an unknown/expired token returns None; we still report
    // success so the route is idempotent + non-enumerable.
    let user = connect_users::logout_session(token);
    (CliResponse::ok_json(r#"{"success":true}"#.to_string()), user)
}

/// `GET /cli/auth/whoami` (authorized — owner OR connect-user) →
/// `{username, owner, role, mustChangePassword, …, firstName, lastName,
/// displayName}` (names effective, 0.46.0; first/last `null` when unset).
///
/// - Owner token → `{"username":null,"owner":true,"role":"owner",
///   "mustChangePassword":false}`.
/// - Connect-user session → `{"username":"<name>","owner":false,
///   "role":"<role>","mustChangePassword":<bool>}`.
///
/// The dispatcher resolves which by checking the owner token first, then
/// the session; it passes the result in. `role` (K2SO #629) lets the client
/// gate the Users/Access management UI + the role selector.
/// `mustChangePassword` (K2 Cloud S1, always-present boolean) lets the
/// client render the forced-rotation prompt — whoami stays reachable
/// while the session is otherwise restricted. `ticketMe` is the Tickets
/// board's "me" (`feedback_routes::my_assignee_names`).
pub fn handle_whoami(
    username: Option<String>,
    owner: bool,
    role: connect_users::Role,
) -> CliResponse {
    let must_change = username
        .as_deref()
        .map(connect_users::must_change_password)
        .unwrap_or(false);
    // Clone permissions (prd-clone-carries-threads-and-vault-v1 §4.2):
    // the client hides "Clone to This Computer" / the Clone dialog when
    // these are false. The daemon's clone gate is the real check.
    let can_clone = owner
        || role == connect_users::Role::Owner
        || username.as_deref().is_some_and(connect_users::can_clone);
    let personal = owner
        || role == connect_users::Role::Owner
        || k2_core::app_settings::load().allow_clone_personal_computers;
    // Tickets "me" (Mine / Waiting on me): the daemon's one definition,
    // shared with `waiting-count?me=1`, so the board and badge agree.
    let ticket_me = crate::feedback_routes::my_assignee_names_now(owner, username.as_deref());
    // 0.46.0 person names, effective: the owner's for the owner token or
    // an owner-linked login. Display only — `username` stays the id.
    let names = k2_core::person_name::load_effective(if owner {
        k2_core::notify_prefs::OWNER
    } else {
        username.as_deref().unwrap_or(k2_core::notify_prefs::OWNER)
    });
    CliResponse::ok_json(
        serde_json::json!({
            "username": username,
            "owner": owner,
            "role": role.as_wire(),
            "mustChangePassword": must_change,
            // 0.46.10: always present; true for a Voice & Chat only login
            // (prd-voice-chat-only-members-v1 §8.1).
            "voiceChatOnly": !owner && role == connect_users::Role::VoiceChat,
            "canClone": can_clone,
            "clonePersonalComputers": personal,
            "ticketMe": ticket_me,
            "firstName": names.first_name,
            "lastName": names.last_name,
            "displayName": names.display_name,
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // `$HOME` is process-global: every HOME-swapping test in this crate
    // must serialize on the ONE crate-wide lock via
    // `crate::test_support::with_temp_home` — a module-local lock would
    // still race the TempHome tests in other modules (federation_drain,
    // update jobs, …). See test_support.rs's module doc.
    use crate::test_support::with_temp_home;

    #[test]
    fn add_rejects_malformed_body() {
        let r = handle_add(b"not json");
        assert_eq!(r.status, "400 Bad Request");
    }

    #[test]
    fn login_malformed_body_is_generic_401() {
        let r = handle_login(b"not json");
        assert_eq!(r.status, "401 Unauthorized");
        assert!(r.body.contains("invalid username or password"));
    }

    #[test]
    fn logout_unknown_token_is_idempotent_success() {
        // An unknown/expired token logs out to a generic success (no
        // enumeration); no temp HOME needed — it can't match any record.
        let r = handle_logout("not-a-real-session-token");
        assert_eq!(r.status, "200 OK");
        assert!(r.body.contains("\"success\":true"), "got: {}", r.body);
    }

    #[test]
    fn logout_deletes_the_callers_persisted_session() {
        // Seed a session in a sandboxed HOME, then confirm handle_logout
        // deletes it (validate_session goes None afterward).
        with_temp_home(|| {
            connect_users::add_user("logoutu", "password1").expect("add");
            let tok = connect_users::create_session("logoutu");
            assert_eq!(
                connect_users::validate_session(&tok),
                Some("logoutu".to_string())
            );
            let r = handle_logout(&tok);
            assert_eq!(r.status, "200 OK");
            assert_eq!(
                connect_users::validate_session(&tok),
                None,
                "logout must delete the caller's session"
            );
        });
    }

    #[test]
    fn whoami_owner_shape() {
        let r = handle_whoami(None, true, connect_users::Role::Owner);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["owner"], serde_json::json!(true));
        assert_eq!(v["username"], serde_json::Value::Null);
        assert_eq!(v["role"], serde_json::json!("owner"));
    }

    #[test]
    fn whoami_connect_user_shape() {
        let r = handle_whoami(
            Some("alice".to_string()),
            false,
            connect_users::Role::Admin,
        );
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["owner"], serde_json::json!(false));
        assert_eq!(v["username"], serde_json::json!("alice"));
        assert_eq!(v["role"], serde_json::json!("admin"));
    }

    #[test]
    fn set_role_rejects_invalid_role_string() {
        let r = handle_set_role(connect_users::Role::Owner, false, br#"{"username":"bob","role":"superuser"}"#);
        assert_eq!(r.status, "400 Bad Request");
        assert!(r.body.contains("invalid role"), "got: {}", r.body);
    }

    #[test]
    fn set_role_malformed_body_is_400() {
        let r = handle_set_role(connect_users::Role::Owner, false, b"not json");
        assert_eq!(r.status, "400 Bad Request");
    }

    #[test]
    fn set_role_refuses_viewer_with_the_removal_message() {
        // The Viewer role was removed: "viewer" is a 400 with the
        // removal text, and the stored role is untouched.
        with_temp_home(|| {
            connect_users::add_user("viewer_wire", "password1").expect("add");
            let r = handle_set_role(connect_users::Role::Owner, false, br#"{"username":"viewer_wire","role":"viewer"}"#);
            assert_eq!(r.status, "400 Bad Request", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json body");
            assert_eq!(v["error"], connect_users::VIEWER_ROLE_REMOVED);
            assert_eq!(
                connect_users::role_for_user("viewer_wire"),
                Some(connect_users::Role::Member)
            );
        });
    }

    #[test]
    fn admin_cannot_remove_owner_403() {
        // Route-level: an Admin actor removing an Owner-role target is
        // rejected with 403 before remove_user runs (K2SO #629). Seed a
        // store in a sandboxed HOME so the role lookup resolves.
        with_temp_home(|| {
            connect_users::add_user("theowner", "password1").expect("add owner");
            connect_users::set_role("theowner", connect_users::Role::Owner).expect("promote");

            // Admin actor → can_act_on(Admin, Owner) is false → 403, no delete.
            let r = handle_remove(connect_users::Role::Admin, br#"{"username":"theowner"}"#);
            assert_eq!(r.status, "403 Forbidden", "Admin must not remove an Owner");
            assert!(
                connect_users::role_for_user("theowner").is_some(),
                "owner must still exist after the 403"
            );

            // Owner actor → can_act_on(Owner, Owner) is true → succeeds
            // (another active Owner stays, so the last-Owner rule passes).
            connect_users::add_user("otherowner", "password1").expect("add second owner");
            connect_users::set_role("otherowner", connect_users::Role::Owner).expect("promote");
            let r = handle_remove(connect_users::Role::Owner, br#"{"username":"theowner"}"#);
            assert_eq!(r.status, "200 OK", "Owner may remove an Owner");
            assert!(connect_users::role_for_user("theowner").is_none());
        });
    }

    // ── Last-Owner guard: remove, demote and disable each refuse to leave
    // the server with no active Owner login, for every caller.

    fn owner_login(name: &str) {
        connect_users::add_user(name, "password1").expect("add");
        connect_users::set_role(name, connect_users::Role::Owner).expect("owner");
    }

    fn assert_last_owner(r: &CliResponse, what: &str) {
        assert_eq!(r.status, "409 Conflict", "{what}: body {}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json body");
        assert_eq!(v["error"], "last_owner", "{what}: {v}");
        assert_eq!(v["message"], "This is the server's last Owner. Make someone else an Owner first.", "{what}: {v}");
    }

    fn row(name: &str) -> connect_users::ConnectUserView {
        connect_users::list_users().expect("list").into_iter().find(|u| u.username == name).expect("row")
    }

    #[test]
    fn remove_refuses_the_last_owner_and_allows_one_of_two() {
        with_temp_home(|| {
            owner_login("solo");
            let r = handle_remove(connect_users::Role::Owner, br#"{"username":"solo"}"#);
            assert_last_owner(&r, "remove the only Owner");
            assert_eq!(connect_users::role_for_user("solo"), Some(connect_users::Role::Owner), "still there");

            owner_login("second");
            let r = handle_remove(connect_users::Role::Owner, br#"{"username":"solo"}"#);
            assert_eq!(r.status, "200 OK", "another active Owner stays: {}", r.body);
            assert_eq!(connect_users::role_for_user("solo"), None);
            let r = handle_remove(connect_users::Role::Owner, br#"{"username":"second"}"#);
            assert_last_owner(&r, "remove the Owner left");
        });
    }

    #[test]
    fn demote_refuses_the_last_owner_for_every_caller_and_allows_one_of_two() {
        with_temp_home(|| {
            owner_login("solo");
            for to in ["admin", "member", "voice_chat"] {
                let body = format!(r#"{{"username":"solo","role":"{to}"}}"#);
                // An Owner login's session, then the owner token: the token
                // doesn't count as an Owner and isn't let past the rule.
                assert_last_owner(&handle_set_role(connect_users::Role::Owner, false, body.as_bytes()), &format!("session demotes to {to}"));
                let (r, changed) = handle_set_role_audited(connect_users::Role::Owner, true, body.as_bytes());
                assert_last_owner(&r, &format!("owner token demotes to {to}"));
                assert!(changed.is_none(), "no audit change for a refusal");
                assert_eq!(connect_users::role_for_user("solo"), Some(connect_users::Role::Owner));
            }
            // Owner to Owner is no demotion.
            let r = handle_set_role(connect_users::Role::Owner, false, br#"{"username":"solo","role":"owner"}"#);
            assert_eq!(r.status, "200 OK", "{}", r.body);

            owner_login("second");
            let r = handle_set_role(connect_users::Role::Owner, false, br#"{"username":"solo","role":"member"}"#);
            assert_eq!(r.status, "200 OK", "another active Owner stays: {}", r.body);
            assert_eq!(connect_users::role_for_user("solo"), Some(connect_users::Role::Member));
            let r = handle_set_role(connect_users::Role::Owner, true, br#"{"username":"second","role":"admin"}"#);
            assert_last_owner(&r, "demote the Owner left");
        });
    }

    #[test]
    fn disable_refuses_the_last_owner_and_allows_one_of_two() {
        with_temp_home(|| {
            owner_login("solo");
            let r = handle_set_disabled(connect_users::Role::Owner, br#"{"username":"solo","disabled":true}"#);
            assert_last_owner(&r, "disable the only Owner");
            assert!(!row("solo").disabled, "sign-in still on");

            owner_login("second");
            let r = handle_set_disabled(connect_users::Role::Owner, br#"{"username":"solo","disabled":true}"#);
            assert_eq!(r.status, "200 OK", "another active Owner stays: {}", r.body);
            assert!(row("solo").disabled);
            let r = handle_set_disabled(connect_users::Role::Owner, br#"{"username":"second","disabled":true}"#);
            assert_last_owner(&r, "disable the Owner left");
            // Turning sign-in back on is never refused.
            let r = handle_set_disabled(connect_users::Role::Owner, br#"{"username":"solo","disabled":false}"#);
            assert_eq!(r.status, "200 OK", "{}", r.body);
        });
    }

    #[test]
    fn a_disabled_or_locked_owner_is_not_an_active_owner() {
        with_temp_home(|| {
            owner_login("live");
            owner_login("off");
            connect_users::set_disabled("off", true).expect("disable");
            assert_last_owner(&handle_remove(connect_users::Role::Owner, br#"{"username":"live"}"#), "a disabled Owner doesn't count");

            owner_login("locked");
            for _ in 0..connect_users::LOCKOUT_THRESHOLD {
                let _ = connect_users::check_and_record("locked", "wrong-password");
            }
            assert!(connect_users::is_locked("locked"), "rig: locked out");
            assert_last_owner(
                &handle_set_role(connect_users::Role::Owner, false, br#"{"username":"live","role":"member"}"#),
                "a locked-out Owner doesn't count",
            );
            // Removing the disabled Owner takes no active Owner away.
            let r = handle_remove(connect_users::Role::Owner, br#"{"username":"off"}"#);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            connect_users::clear_lockout("locked").expect("unlock");
            let r = handle_set_role(connect_users::Role::Owner, false, br#"{"username":"live","role":"member"}"#);
            assert_eq!(r.status, "200 OK", "the unlocked Owner counts again: {}", r.body);
        });
    }

    #[test]
    fn change_password_owner_no_username_is_401() {
        // Owner (daemon token) resolves to no session username → barred.
        let r = handle_change_password(
            None,
            br#"{"currentPassword":"x","newPassword":"longenough"}"#,
        );
        assert_eq!(r.status, "401 Unauthorized");
    }

    #[test]
    fn change_password_malformed_body_is_400() {
        let r = handle_change_password(Some("alice".to_string()), b"not json");
        assert_eq!(r.status, "400 Bad Request");
    }

    /// K2 Companion 2026-11-17: the temporary password kept as the new one
    /// is refused like the App door does; a wrong current password, a lock
    /// and no session each get their own answer.
    #[test]
    fn change_password_answers_name_what_went_wrong() {
        with_temp_home(|| {
            connect_users::add_user("cp_codes", "temporary-1").expect("add");
            connect_users::set_must_change_password("cp_codes", true).expect("flag");
            let call = |current: &str, new: &str| {
                let body = serde_json::json!({ "currentPassword": current, "newPassword": new }).to_string();
                let r = handle_change_password(Some("cp_codes".to_string()), body.as_bytes());
                let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
                (r.status, v)
            };
            let (status, v) = call("temporary-1", "temporary-1");
            assert_eq!(status, "400 Bad Request");
            assert_eq!(v["error"], "password_unchanged", "{v}");
            assert!(connect_users::must_change_password("cp_codes"), "nothing changed");

            let (status, v) = call("wrong-1", "brand-new-1");
            assert_eq!(status, "401 Unauthorized");
            assert_eq!(v["error"], "current_password_wrong", "{v}");
            for n in 2..connect_users::LOCKOUT_THRESHOLD {
                let (status, _) = call(&format!("wrong-{n}"), "brand-new-1");
                assert_eq!(status, "401 Unauthorized", "wrong guess {n}");
            }
            let (status, v) = call("wrong-5", "brand-new-1");
            assert_eq!(status, "423 Locked", "the fifth wrong guess locks: {v}");
            assert_eq!(v["error"], "locked", "{v}");
            let secs = v["retryAfterSecs"].as_i64().expect("retryAfterSecs");
            assert!(secs > 0 && secs <= connect_users::LOCKOUT_DURATION_MINUTES * 60, "{v}");
            let (status, v) = call("temporary-1", "brand-new-1");
            assert_eq!(status, "423 Locked", "locked: the right password too: {v}");
            assert_eq!(v.as_object().map(|o| o.len()), Some(2), "exactly {{error, retryAfterSecs}}: {v}");

            let r = handle_change_password(None, br#"{"currentPassword":"x","newPassword":"longenough"}"#);
            assert_eq!((r.status, r.body.as_str()), ("401 Unauthorized", r#"{"error":"unauthorized"}"#));
        });
    }

    // ── K2 Cloud S1 — mustChangePassword wire shapes ─────────────────

    /// Re-review L4: a voice_chat add with neither flag is fixed and kept; a
    /// Member's stays temporary and not fixed; explicit flags win.
    #[test]
    fn voice_chat_add_defaults_to_a_fixed_kept_password() {
        use connect_users::Role::{Member, VoiceChat};
        assert_eq!(add_password_flags(VoiceChat, None, None), (false, true));
        assert_eq!(add_password_flags(VoiceChat, Some(false), None), (false, true));
        assert_eq!(add_password_flags(VoiceChat, Some(true), None), (true, false), "asked for temporary: not fixed");
        assert_eq!(add_password_flags(VoiceChat, None, Some(false)), (false, false));
        assert_eq!(add_password_flags(VoiceChat, Some(true), Some(true)), (false, true), "fixed is never temporary");
        assert_eq!(add_password_flags(Member, None, None), (true, false));
        assert_eq!(add_password_flags(Member, Some(false), None), (false, false));
        assert_eq!(add_password_flags(Member, None, Some(true)), (false, true));
        with_temp_home(|| {
            let r = handle_add(br#"{"username":"vcdefault","password":"password1","role":"voice_chat"}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!((v["mustChangePassword"].clone(), v["fixedPassword"].clone()), (serde_json::json!(false), serde_json::json!(true)), "{v}");
            assert!(connect_users::is_fixed_password("vcdefault"));
            assert!(!connect_users::must_change_password("vcdefault"));
            let r = handle_add(br#"{"username":"vcnotfixed","password":"password1","role":"voice_chat","fixedPassword":false}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            assert!(!connect_users::is_fixed_password("vcnotfixed"));
            assert!(!connect_users::must_change_password("vcnotfixed"));
            let r = handle_add(br#"{"username":"memdefault","password":"password1"}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            assert!(!connect_users::is_fixed_password("memdefault"));
            assert!(connect_users::must_change_password("memdefault"));
        });
    }

    #[test]
    fn add_accepts_must_change_password_and_flags_the_user() {
        with_temp_home(|| {
            // Opt-in true → flagged.
            let r = handle_add(
                br#"{"username":"mcp_new","password":"password1","mustChangePassword":true}"#,
            );
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            assert!(r.body.contains("\"success\":true"), "got: {}", r.body);
            assert!(connect_users::must_change_password("mcp_new"));

            // 0.46.8: field absent → temporary (true), and the answer says so.
            let r = handle_add(br#"{"username":"mcp_absent","password":"password1"}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["mustChangePassword"], serde_json::json!(true), "{v}");
            assert!(connect_users::must_change_password("mcp_absent"));

            // Explicit false → kept (the owner's own login, service users).
            let r = handle_add(
                br#"{"username":"mcp_plain","password":"password1","mustChangePassword":false}"#,
            );
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["mustChangePassword"], serde_json::json!(false), "{v}");
            assert!(!connect_users::must_change_password("mcp_plain"));
        });
    }

    #[test]
    fn list_rows_carry_must_change_password() {
        with_temp_home(|| {
            let r = handle_add(br#"{"username":"lst_temp","password":"password1"}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let r = handle_add(
                br#"{"username":"lst_kept","password":"password1","mustChangePassword":false}"#,
            );
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let r = handle_list();
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            let rows = v["users"].as_array().expect("users array");
            let flag = |name: &str| -> serde_json::Value {
                rows.iter()
                    .find(|u| u["username"] == name)
                    .unwrap_or_else(|| panic!("no row {name}: {v}"))["mustChangePassword"]
                    .clone()
            };
            assert_eq!(flag("lst_temp"), serde_json::json!(true));
            assert_eq!(flag("lst_kept"), serde_json::json!(false));
        });
    }

    /// This computer's own user check for the test thread (never a real
    /// prompt), cleared on drop.
    struct Check;

    impl Check {
        fn answers(method: Option<&'static str>, approve: bool) -> Self {
            crate::vault_routes::presence::fake::set(Some(crate::vault_routes::presence::fake::Fake { method, approve }));
            Check
        }
    }

    impl Drop for Check {
        fn drop(&mut self) {
            crate::vault_routes::presence::fake::set(None);
        }
    }

    /// 0.47.0: the owner token sets ANY login's password (a
    /// Member's, an Admin's) by role, with no check on this computer (none
    /// here, or a prompt that would be declined: never asked).
    #[test]
    fn owner_token_reset_of_any_login_needs_no_check() {
        use crate::vault_routes::presence;
        with_temp_home(|| {
            connect_users::add_user("chk_mem", "password1").expect("add");
            connect_users::add_user("chk_adm", "password1").expect("add");
            connect_users::set_role("chk_adm", connect_users::Role::Admin).expect("admin");
            let status = |r: &CliResponse| r.status[..3].parse::<u16>().expect("status");
            for (who, offered) in [("chk_mem", Some(presence::LOCAL_AUTH)), ("chk_adm", None)] {
                let _c = Check::answers(offered, false);
                let body = format!(r#"{{"username":"{who}","password":"another pw 123","mustChangePassword":false}}"#);
                let r = handle_set_password_as(&SetPasswordActor::OwnerToken, body.as_bytes());
                assert_eq!(status(&r), 200, "{who}: {}", r.body);
                assert!(matches!(connect_users::check_and_record(who, "another pw 123"), connect_users::LoginOutcome::Ok), "{who}'s password is set");
            }
        });
    }

    /// 0.47.0: with the owner token, raising a login to Admin
    /// and turning a disabled Admin login back on go by role, with no check
    /// on this computer, like Member and Voice & Chat only changes,
    /// lowering and disabling.
    #[test]
    fn owner_token_admin_steps_need_no_check() {
        with_temp_home(|| {
            for u in ["adm_new", "adm_low", "adm_off", "mem_off"] {
                connect_users::add_user(u, "password1").expect("add");
            }
            let status = |r: &CliResponse| r.status[..3].parse::<u16>().expect("status");
            let _c = Check::answers(None, false);
            let r = handle_set_role(connect_users::Role::Owner, true, br#"{"username":"adm_new","role":"admin"}"#);
            assert_eq!(status(&r), 200, "raised, no check: {}", r.body);
            assert_eq!(connect_users::role_for_user("adm_new"), Some(connect_users::Role::Admin));
            let r = handle_set_role(connect_users::Role::Owner, true, br#"{"username":"adm_low","role":"voice_chat"}"#);
            assert_eq!(status(&r), 200, "{}", r.body);
            let r = handle_set_role(connect_users::Role::Owner, true, br#"{"username":"adm_new","role":"member"}"#);
            assert_eq!(status(&r), 200, "lowered: {}", r.body);
            assert_eq!(connect_users::role_for_user("adm_new"), Some(connect_users::Role::Member));
            // Turning a disabled Admin login back on, and a Member; disabling.
            connect_users::set_role("adm_off", connect_users::Role::Admin).expect("admin");
            connect_users::set_disabled("adm_off", true).expect("disable");
            connect_users::set_disabled("mem_off", true).expect("disable");
            let r = handle_set_disabled_as(connect_users::Role::Owner, true, br#"{"username":"adm_off","disabled":false}"#);
            assert_eq!(status(&r), 200, "{}", r.body);
            assert!(!login_is_disabled("adm_off"), "back on, no check");
            let r = handle_set_disabled_as(connect_users::Role::Owner, true, br#"{"username":"mem_off","disabled":false}"#);
            assert_eq!(status(&r), 200, "{}", r.body);
            let r = handle_set_disabled_as(connect_users::Role::Owner, true, br#"{"username":"adm_new","disabled":true}"#);
            assert_eq!(status(&r), 200, "{}", r.body);
            assert!(login_is_disabled("adm_new"));
        });
    }

    #[test]
    fn owner_token_reset_is_temporary_except_on_the_owners_own_login() {
        // The owner at this computer approves each change (0.46.20).
        let _c = Check::answers(Some(crate::vault_routes::presence::LOCAL_AUTH), true);
        with_temp_home(|| {
            connect_users::add_user("rst_other", "password1").expect("add");
            connect_users::add_user("rst_me", "password1").expect("add");
            connect_users::set_role("rst_me", connect_users::Role::Admin).expect("the owner's admin login");
            connect_users::add_user("rst_mem", "password1").expect("add");
            k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["rst_me", "rst_mem"] }))
                .expect("link the owner's login");

            // 0.46.20: a linked Member is not the owner's own login (the one
            // link rule): its reset is temporary like anyone else's.
            let r = handle_set_password_as(
                &SetPasswordActor::OwnerToken,
                br#"{"username":"rst_mem","password":"newpass123"}"#,
            );
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!((v["mustChangePassword"].clone(), v["ownLogin"].clone()), (serde_json::json!(true), serde_json::json!(false)), "{v}");

            // Someone else: absent → temporary.
            let r = handle_set_password_as(
                &SetPasswordActor::OwnerToken,
                br#"{"username":"rst_other","password":"newpass123"}"#,
            );
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["mustChangePassword"], serde_json::json!(true), "{v}");
            assert!(connect_users::must_change_password("rst_other"));

            // Explicit false from the owner token still works.
            let r = handle_set_password_as(
                &SetPasswordActor::OwnerToken,
                br#"{"username":"rst_other","password":"newpass124","mustChangePassword":false}"#,
            );
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            assert!(!connect_users::must_change_password("rst_other"));

            // The owner's own login: a self change, not temporary.
            let r = handle_set_password_as(
                &SetPasswordActor::OwnerToken,
                br#"{"username":"rst_me","password":"newpass125"}"#,
            );
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["mustChangePassword"], serde_json::json!(false), "{v}");
            assert_eq!(v["ownLogin"], serde_json::json!(true), "{v}");
            assert!(!connect_users::must_change_password("rst_me"));

            // 0.46.18: your own password is never temporary, even when the
            // body asks for it, and the audit facts say so.
            let reply = set_password_reply(
                &SetPasswordActor::OwnerToken,
                br#"{"username":"rst_me","password":"newpass126","mustChangePassword":true}"#,
            );
            assert_eq!(reply.response.status, "200 OK", "body: {}", reply.response.body);
            assert_eq!(reply.facts, Some(SetPasswordFacts { must_change_password: false, own_login: true }));
            assert!(!connect_users::must_change_password("rst_me"));
            let other = set_password_reply(
                &SetPasswordActor::OwnerToken,
                br#"{"username":"rst_other","password":"newpass127"}"#,
            );
            assert_eq!(other.facts, Some(SetPasswordFacts { must_change_password: true, own_login: false }));
            assert_eq!(
                other.facts.expect("facts").audit_detail(),
                serde_json::json!({ "mustChangePassword": true, "ownLogin": false })
            );
        });
    }

    /// 0.46.18: a session resetting its own login keeps the password, for
    /// any role that reaches the route; someone else's is temporary unless
    /// the body says false. A refused reset has no facts.
    #[test]
    fn a_sessions_own_reset_is_kept_and_someone_elses_is_temporary() {
        with_temp_home(|| {
            connect_users::add_user("ses_me", "password1").expect("add");
            connect_users::set_role("ses_me", connect_users::Role::Owner).expect("owner");
            connect_users::add_user("ses_other", "password1").expect("add");
            let me = SetPasswordActor::Session { username: "ses_me".to_string(), role: connect_users::Role::Owner };

            let reply = set_password_reply(&me, br#"{"username":"ses_me","password":"newpass123"}"#);
            assert_eq!(reply.response.status, "200 OK", "body: {}", reply.response.body);
            let v: serde_json::Value = serde_json::from_str(&reply.response.body).expect("json");
            assert_eq!((v["mustChangePassword"].clone(), v["ownLogin"].clone()), (serde_json::json!(false), serde_json::json!(true)), "{v}");
            assert_eq!(reply.facts, Some(SetPasswordFacts { must_change_password: false, own_login: true }));
            assert!(!connect_users::must_change_password("ses_me"));
            let reply = set_password_reply(&me, br#"{"username":"ses_me","password":"newpass124","mustChangePassword":true}"#);
            assert_eq!(reply.facts, Some(SetPasswordFacts { must_change_password: false, own_login: true }));
            assert!(!connect_users::must_change_password("ses_me"), "never temporary for yourself");

            let reply = set_password_reply(&me, br#"{"username":"ses_other","password":"newpass125"}"#);
            assert_eq!(reply.facts, Some(SetPasswordFacts { must_change_password: true, own_login: false }));
            assert!(connect_users::must_change_password("ses_other"));
            let reply = set_password_reply(&me, br#"{"username":"ses_other","password":"newpass126","mustChangePassword":false}"#);
            assert_eq!(reply.facts, Some(SetPasswordFacts { must_change_password: false, own_login: false }));
            assert!(!connect_users::must_change_password("ses_other"), "Let them keep this password");

            let reply = set_password_reply(&me, br#"{"username":"ses_ghost","password":"newpass127"}"#);
            assert_eq!(reply.response.status, "400 Bad Request", "body: {}", reply.response.body);
            assert_eq!(reply.facts, None);
        });
    }

    /// 0.46.18: a temporary password's sign-in says what to do next; an
    /// ordinary one carries no hint.
    #[test]
    fn a_restricted_sign_in_carries_the_temporary_password_hint() {
        with_temp_home(|| {
            connect_users::add_user("hint_user", "password1").expect("add");
            let r = handle_login(br#"{"username":"hint_user","password":"password1"}"#);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v.get("hint"), None, "{v}");
            connect_users::set_must_change_password("hint_user", true).expect("flag");
            let r = handle_login(br#"{"username":"hint_user","password":"password1"}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["mustChangePassword"], serde_json::json!(true), "{v}");
            assert_eq!(
                v["hint"],
                "This password is temporary. Sign in on the desktop and choose a new one, then pair from Settings → Network → Companion with a QR code.",
                "{v}"
            );
        });
    }

    #[test]
    fn login_response_carries_always_present_must_change_password() {
        with_temp_home(|| {
            connect_users::add_user("mcp_login", "password1").expect("add");

            // Unflagged → the field is PRESENT and false (pinned: always-
            // present boolean, never omitted).
            let r = handle_login(br#"{"username":"mcp_login","password":"password1"}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(
                v["mustChangePassword"],
                serde_json::json!(false),
                "must be an always-present boolean: {v}"
            );
            assert!(v["token"].is_string(), "login still returns a token: {v}");

            // Flagged → true.
            connect_users::set_must_change_password("mcp_login", true).expect("flag");
            let r = handle_login(br#"{"username":"mcp_login","password":"password1"}"#);
            assert_eq!(r.status, "200 OK", "body: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(v["mustChangePassword"], serde_json::json!(true));
        });
    }

    #[test]
    fn whoami_carries_must_change_password() {
        with_temp_home(|| {
            connect_users::add_user("mcp_who", "password1").expect("add");
            connect_users::set_must_change_password("mcp_who", true).expect("flag");

            let r = handle_whoami(
                Some("mcp_who".to_string()),
                false,
                connect_users::Role::Member,
            );
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(v["mustChangePassword"], serde_json::json!(true));

            // Owner identity is NEVER flagged.
            let r = handle_whoami(None, true, connect_users::Role::Owner);
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(v["mustChangePassword"], serde_json::json!(false));
        });
    }

    fn json(r: &CliResponse) -> serde_json::Value {
        serde_json::from_str(&r.body).expect("json body")
    }

    /// 0.46.0: users/add takes optional names, validates them before
    /// creating anything, and GET /cli/users carries them.
    #[test]
    fn add_with_names_and_list_carries_them() {
        with_temp_home(|| {
            let r = handle_add(br#"{"username":"named","password":"password1","firstName":" Anna ","lastName":"Smith"}"#);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let r = handle_add(br#"{"username":"plain","password":"password1"}"#);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let r = handle_add(br#"{"username":"badname","password":"password1","lastName":"<b>x</b>"}"#);
            assert_eq!(r.status, "400 Bad Request", "{}", r.body);
            let long = format!(r#"{{"username":"longname","password":"password1","firstName":"{}"}}"#, "a".repeat(65));
            let r = handle_add(long.as_bytes());
            assert_eq!(r.status, "400 Bad Request", "{}", r.body);

            let v = json(&handle_list());
            let users = v["users"].as_array().expect("users");
            let names: Vec<&str> = users.iter().map(|u| u["username"].as_str().expect("username")).collect();
            assert_eq!(names.len(), 2, "a bad name creates no user: {names:?}");
            let row = |n: &str| users.iter().find(|u| u["username"] == n).unwrap_or_else(|| panic!("no row {n}")).clone();
            let named = row("named");
            assert_eq!(named["firstName"], "Anna");
            assert_eq!(named["lastName"], "Smith");
            assert_eq!(named["displayName"], "Anna Smith");
            // S32 K28: each row carries the login's id (Admin Access joins
            // `connect` chat grants on it).
            assert_eq!(named["id"].as_str(), connect_users::user_uuid("named").unwrap().as_deref());
            assert!(named["id"].as_str().is_some_and(|i| i.len() == 36), "{named}");
            let plain = row("plain");
            assert_eq!(plain["firstName"], serde_json::Value::Null);
            assert_eq!(plain["lastName"], serde_json::Value::Null);
            assert_eq!(plain["displayName"], "plain");
        });
    }

    /// 0.46.0: whoami carries the effective names — the linked account's
    /// for the owner token ("Owner" with none linked), the login's own
    /// otherwise (null + username when unset).
    #[test]
    fn whoami_carries_effective_names() {
        with_temp_home(|| {
            connect_users::add_user("who_a", "password1").expect("add");
            connect_users::add_user("who_z", "password1").expect("add");
            connect_users::set_role("who_z", connect_users::Role::Admin).expect("admin");

            let v = json(&handle_whoami(Some("who_a".into()), false, connect_users::Role::Member));
            assert_eq!(v["firstName"], serde_json::Value::Null);
            assert_eq!(v["lastName"], serde_json::Value::Null);
            assert_eq!(v["displayName"], "who_a");
            let v = json(&handle_whoami(None, true, connect_users::Role::Owner));
            assert_eq!(v["firstName"], serde_json::Value::Null);

            assert_eq!(v["lastName"], serde_json::Value::Null);
            assert_eq!(v["displayName"], "Owner", "no linked account");

            connect_users::set_names("who_a", Some("Anna"), None).expect("names");
            k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["who_z"] })).expect("link");
            let v = json(&handle_whoami(None, true, connect_users::Role::Owner));
            assert_eq!(v["firstName"], serde_json::Value::Null);
            assert_eq!(v["displayName"], "who_z", "a nameless linked account: its username");
            connect_users::set_names("who_z", Some("Rosita"), Some("Long")).expect("owner names");
            let v = json(&handle_whoami(Some("who_a".into()), false, connect_users::Role::Member));
            assert_eq!(v["firstName"], "Anna");
            assert_eq!(v["lastName"], serde_json::Value::Null);
            assert_eq!(v["displayName"], "Anna");
            assert_eq!(v["username"], "who_a", "the username stays the identity");
            let v = json(&handle_whoami(None, true, connect_users::Role::Owner));
            assert_eq!(v["firstName"], "Rosita");
            assert_eq!(v["lastName"], "Long");
            assert_eq!(v["displayName"], "Rosita Long");
            let v = json(&handle_whoami(Some("who_z".into()), false, connect_users::Role::Admin));
            assert_eq!(v["displayName"], "Rosita Long", "the linked login's own names are the owner's");
            assert_eq!(v["username"], "who_z");
        });
    }
}

#[cfg(test)]
#[path = "connect_users_add_tests.rs"]
mod add_tests;
