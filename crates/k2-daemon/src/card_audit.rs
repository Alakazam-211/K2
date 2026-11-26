//! The card answer record's writers (prd-permission-card-tiers-v1 §7.3,
//! §7.4; S2): who answered (from the credential, never the body), how
//! they signed in, where, and what was shown (`shown_sha256`), turned into
//! one `k2_core::card_answers` row per event on every answer path.
//!
//! - **Approver.** From the answering credential: the owner token
//!   (`owner_token`), a Connect login (`login`, keyed by its stable
//!   `ConnectUser.id`, never the name), an App user (`app_user`,
//!   `app:<app>:<principal id>`; no name is stored), or K2 itself (`k2`, on
//!   closes and expiries).
//! - **auth_method / session_minted_by.** The dispatcher binds the
//!   presented login session ([`with_presented_token`]): a paired phone's
//!   device session is `device_pair` (with who made its pairing code:
//!   `owner_token`, `login:<id>` or `self`), any other login `password`.
//! - **surface.** `observed` from the credential where it can be (a device
//!   session → `phone`, a guest pass → `app`, a Garden widget → `garden`),
//!   else `claimed` from the answer's `client` field.
//! - **shown_sha256.** The sha256 of a canonical JSON object
//!   (`k2-card-shown/1`, keys sorted, no whitespace) of what the card
//!   shows, computed from the stored card (fixed at ask time), so every
//!   viewer is served the same value and an answer may echo it.

use std::cell::RefCell;
use std::collections::HashMap;

use k2_core::card_answers::{self as store, NewRow};
use k2_core::overlay::doc::{ChoiceBody, HandoffCardBody, OverlayDoc, SecretBody};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;

thread_local! {
    /// The presented login session of the request being answered (set by
    /// the dispatcher on the Thread and approve doors).
    static SESSION: RefCell<Option<k2_core::connect_users::SessionAuth>> = const { RefCell::new(None) };
}

/// Run `f` with the presented token's login session bound (none for the
/// owner token, a passport or an App pass).
pub(crate) fn with_presented_token<T>(token: Option<&str>, f: impl FnOnce() -> T) -> T {
    let auth = token.filter(|t| !t.is_empty()).and_then(k2_core::connect_users::session_auth);
    SESSION.with(|s| {
        let prev = s.replace(auth);
        let out = f();
        s.replace(prev);
        out
    })
}

/// The token a request presented: its bearer header, else the query's
/// token (the dispatcher's Thread arm passes it to [`with_presented_token`]).
pub(crate) fn presented_token(bearer: Option<&str>, query: &str) -> Option<String> {
    bearer.filter(|s| !s.is_empty()).or_else(|| crate::routes::http::extract_token(query)).map(str::to_string)
}

fn bound_session() -> Option<k2_core::connect_users::SessionAuth> {
    SESSION.with(|s| s.borrow().clone())
}

/// Who answered, as the row records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Approver {
    pub kind: &'static str,
    pub id: String,
    pub name: Option<String>,
    pub role: Option<String>,
    pub auth_method: &'static str,
    pub session_minted_by: Option<String>,
    /// The surface the credential proves, if any.
    pub observed_surface: Option<&'static str>,
}

impl Approver {
    /// The owner daemon token.
    pub(crate) fn owner_token() -> Self {
        Approver {
            kind: "owner_token",
            id: "owner".into(),
            name: None,
            role: Some("owner".into()),
            auth_method: "owner_token",
            session_minted_by: None,
            observed_surface: None,
        }
    }

    /// A K5 Admin Agent (prd-k5-admin-agent-v3 C-12.1): an agent, by its
    /// passport; never counted as a person's approval.
    pub(crate) fn admin_agent(workspace_id: &str) -> Self {
        Approver {
            kind: "agent",
            id: workspace_id.to_string(),
            name: None,
            role: None,
            auth_method: "passport",
            session_minted_by: None,
            observed_surface: Some("none"),
        }
    }

    /// K2 itself (closes, expiries).
    pub(crate) fn k2() -> Self {
        Approver {
            kind: store::SELF,
            id: store::SELF.into(),
            name: None,
            role: None,
            auth_method: "none",
            session_minted_by: None,
            observed_surface: Some("none"),
        }
    }

    /// A Connect login by name: its stable id, its role now, and how its
    /// bound session signed in.
    pub(crate) fn login(username: &str) -> Self {
        let id = k2_core::connect_users::user_uuid(username).ok().flatten().filter(|i| !i.is_empty()).unwrap_or_else(|| format!("login:{username}"));
        let role = k2_core::connect_users::role_for_user(username).map(role_word);
        let session = bound_session().filter(|s| s.username == username);
        let device = session.as_ref().is_some_and(|s| s.device);
        let minted = session.as_ref().filter(|s| s.device).map(|s| match s.paired_by.as_deref() {
            Some("owner-token") => "owner_token".to_string(),
            Some(p) if p.strip_prefix("user:") == Some(username) => "self".to_string(),
            Some(p) => match p.strip_prefix("user:") {
                Some(other) => format!(
                    "login:{}",
                    k2_core::connect_users::user_uuid(other).ok().flatten().unwrap_or_else(|| other.to_string())
                ),
                None => p.to_string(),
            },
            None => "unknown".to_string(),
        });
        Approver {
            kind: "login",
            id,
            name: Some(username.to_string()),
            role,
            auth_method: if device { "device_pair" } else { "password" },
            session_minted_by: minted,
            observed_surface: device.then_some("phone"),
        }
    }

    /// An App user (guest): `app:<app>:<principal id>`, never a name
    /// (so deleting an App account never touches the record).
    pub(crate) fn guest(pass: &k2_core::skin::SkinPass) -> Self {
        let app = if pass.app.is_empty() { "host" } else { pass.app.as_str() };
        let principal = pass.principal_id.clone().unwrap_or_else(|| format!("pass:{}", pass.id));
        Approver {
            kind: "app_user",
            id: format!("app:{app}:{principal}"),
            name: None,
            role: Some("guest".into()),
            auth_method: "app_session",
            session_minted_by: None,
            observed_surface: Some("app"),
        }
    }

    /// The overlay answer doors: the App pass when one is bound, else the
    /// owner token or the login `session_author` names.
    pub(crate) fn from_author(session_author: &str, skin: Option<&k2_core::skin::SkinPass>) -> Self {
        if let Some(pass) = skin {
            return Self::guest(pass);
        }
        if crate::session_author::is_owner_token(session_author) || session_author == "owner" {
            return Self::owner_token();
        }
        Self::login(session_author)
    }

    /// A vault caller that is a person (never a passport or a guest).
    pub(crate) fn from_vault_actor(a: &k2_vault::Actor) -> Option<Self> {
        match a {
            k2_vault::Actor::Owner => Some(Self::owner_token()),
            k2_vault::Actor::Login { username, .. } => Some(Self::login(username)),
            _ => None,
        }
    }

    /// A permission answerer.
    pub(crate) fn from_answerer(who: &crate::permission::actions::Answerer) -> Self {
        match who {
            crate::permission::actions::Answerer::OwnerToken => Self::owner_token(),
            crate::permission::actions::Answerer::Login { user, .. } => Self::login(user),
            crate::permission::actions::Answerer::AdminAgent(a) => Self::admin_agent(a.workspace_id()),
        }
    }
}

fn role_word(r: k2_core::connect_users::Role) -> String {
    match r {
        k2_core::connect_users::Role::Owner => "owner",
        k2_core::connect_users::Role::Admin => "admin",
        k2_core::connect_users::Role::Member => "member",
        k2_core::connect_users::Role::VoiceChat => "guest",
    }
    .to_string()
}

/// `(surface, surface_source)`: observed from the credential, else the
/// answer's `client` (claimed), else the credential's usual client.
pub(crate) fn surface(params: Option<&HashMap<String, String>>, a: &Approver) -> (String, &'static str) {
    if let Some(s) = a.observed_surface {
        return (s.to_string(), "observed");
    }
    let claimed = params.and_then(|p| p.get("client")).map(|c| c.trim()).and_then(|c| match c {
        "desktop" | "phone" | "web" | "app" | "garden" => Some(c.to_string()),
        "terminal" | "cli" => Some("cli".to_string()),
        _ => None,
    });
    match claimed {
        Some(c) => (c, "claimed"),
        None if a.kind == "owner_token" => ("desktop".into(), "claimed"),
        None => ("web".into(), "claimed"),
    }
}

/// Where it was answered: `app` for an App user, `cli` from a terminal,
/// else `thread` (or the `place` the client names, when it is one of the
/// documented values).
fn place(params: Option<&HashMap<String, String>>, a: &Approver, surface: &str) -> String {
    if a.kind == "app_user" {
        return "app".into();
    }
    if a.kind == store::SELF {
        return "none".into();
    }
    if let Some(p) = params.and_then(|p| p.get("place")).map(|p| p.trim()) {
        if matches!(p, "thread" | "home" | "waiting_list" | "cli" | "phone_approvals") {
            return p.to_string();
        }
    }
    if surface == "cli" {
        "cli".into()
    } else {
        "thread".into()
    }
}

/// A row with the approver, surface, place, ingress and client version
/// filled, and the neutral defaults (`grant none`, `outcome none`,
/// `scope thing`, `on_behalf_of_source none`). The caller sets the rest.
pub(crate) fn base(event: &str, tier: &str, kind: &str, a: &Approver, params: Option<&HashMap<String, String>>) -> NewRow {
    let (surface, source) = surface(params, a);
    let place = place(params, a, &surface);
    NewRow {
        event: event.into(),
        at: 0,
        tier: tier.into(),
        kind: kind.into(),
        asked_by_kind: "agent".into(),
        on_behalf_of_source: "none".into(),
        approver_kind: a.kind.into(),
        approver_id: a.id.clone(),
        approver_name: a.name.clone(),
        approver_role: a.role.clone(),
        auth_method: a.auth_method.into(),
        proof: if a.kind == store::SELF { "none".into() } else { "click".into() },
        surface,
        surface_source: source.into(),
        place,
        ingress: crate::permission::answer::answer_ingress(),
        decision: "answered".into(),
        shown_confirmed: 0,
        scope_kind: "thing".into(),
        grant: "none".into(),
        outcome: "none".into(),
        client_version: params.and_then(|p| p.get("clientVersion").or_else(|| p.get("client_version"))).map(|v| v.chars().take(40).collect()),
        session_minted_by: a.session_minted_by.clone(),
        ..Default::default()
    }
}

/// The asker of a card on `workspace_id`'s Thread: an agent asks for its
/// person, who is the server owner for every agent until each agent has
/// its own recorded person.
pub(crate) fn asked_by_agent(row: &mut NewRow, workspace_id: &str) {
    row.asked_by_kind = "agent".into();
    row.asked_by_workspace_id = Some(workspace_id.to_string());
    row.on_behalf_of = Some("owner".into());
    row.on_behalf_of_source = "owner_default".into();
    row.card_origin.get_or_insert_with(|| "agent".into());
}

/// The asker from a card doc's author: a person's own card is `person`, a
/// shell tab's `shell`, otherwise the Thread's agent.
pub(crate) fn asked_by_doc(row: &mut NewRow, doc: &OverlayDoc, workspace_id: &str) {
    let kind = doc.author.as_ref().map(|a| a.kind.as_str()).unwrap_or("agent");
    match kind {
        "owner" | "user" | "guest" => {
            row.asked_by_kind = "person".into();
            row.asked_by_workspace_id = Some(workspace_id.to_string());
            row.card_origin = Some("person".into());
        }
        "shell" => {
            row.asked_by_kind = "shell".into();
            row.asked_by_workspace_id = Some(workspace_id.to_string());
            row.card_origin = Some("person".into());
        }
        k if k == store::SELF || k == "system" => {
            row.asked_by_kind = store::SELF.into();
            row.card_origin = Some(store::SELF.into());
        }
        _ => asked_by_agent(row, workspace_id),
    }
    if let Some(o) = doc.choice.as_ref().and_then(|c| c.origin.clone()) {
        row.card_origin = Some(o);
    }
}

/// K2 put the card up itself.
pub(crate) fn asked_by_k2(row: &mut NewRow) {
    row.asked_by_kind = store::SELF.into();
    row.on_behalf_of_source = "none".into();
    row.card_origin = Some(store::SELF.into());
}

// ── shown_sha256 (§7.4) ─────────────────────────────────────────────

fn canon(v: Value) -> String {
    store::sha256_hex(v.to_string().as_bytes())
}

/// `choose`: `{v:1, prompt, options:[labels…], allow_custom, meta}`.
pub(crate) fn shown_choice(c: &ChoiceBody) -> String {
    canon(json!({
        "v": 1,
        "prompt": c.prompt,
        "options": c.options.iter().map(|o| o.label.clone()).collect::<Vec<_>>(),
        "allow_custom": c.allow_custom,
        "meta": c.meta,
    }))
}

/// `secret`: `{v:1, name, prompt, scope, hosts, delivery, secret_kind,
/// inject, env_name}` (never a value).
pub(crate) fn shown_secret(s: &SecretBody) -> String {
    canon(json!({
        "v": 1,
        "name": s.name,
        "prompt": s.prompt,
        "scope": s.scope,
        "hosts": s.hosts,
        "delivery": s.delivery,
        "secret_kind": s.secret_kind,
        "inject": s.inject,
        "env_name": s.env_name,
    }))
}

/// `accept` (the handoff card).
pub(crate) fn shown_handoff(h: &HandoffCardBody) -> String {
    canon(json!({
        "v": 1,
        "name": h.name,
        "kind": h.kind,
        "hosts": h.hosts,
        "note": h.note,
        "from": h.from,
    }))
}

/// `accept` from a handoff record (the decide route has the record, not
/// the card): `{v:1, name, from}`.
pub(crate) fn shown_handoff_record(name: &str, from: &str) -> String {
    canon(json!({ "v": 1, "name": name, "from": from }))
}

/// `permission`: the words `text_hash` covers, plus the values and the
/// agent's why the card draws.
pub(crate) fn shown_permission(req: &k2_core::permission::request::PermissionRequest) -> String {
    canon(json!({
        "v": 1,
        "action": req.action,
        "words": req.text_hash,
        "values": req.params,
        "why": req.why,
    }))
}

/// `k2_card`: `{v:1, prompt, options, action_id, params}`.
pub(crate) fn shown_k2_card(c: &ChoiceBody, action: &k2_core::overlay::CardAction) -> String {
    canon(json!({
        "v": 1,
        "prompt": c.prompt,
        "options": c.options.iter().map(|o| o.label.clone()).collect::<Vec<_>>(),
        "action_id": action.id,
        "params": action.params,
    }))
}

/// `signature`: `{v:1, payload_sha256}`.
pub(crate) fn shown_signature(payload_sha256: &str) -> String {
    canon(json!({ "v": 1, "payload_sha256": payload_sha256 }))
}

/// The value served with a card doc (`shownSha256`, §9.2): None for a doc
/// that isn't a card. A permission card's view is hashed from its stored
/// requests by the caller that has them ([`shown_of_doc_with_requests`]).
pub(crate) fn shown_of_doc(doc: &OverlayDoc) -> Option<String> {
    if let Some(c) = &doc.choice {
        return Some(match &c.action {
            Some(a) if a.id == k2_core::permission::CARD_ACTION_PERMISSION || a.id == k2_core::permission::CARD_ACTION_BATCH => {
                shown_permission_card(doc).unwrap_or_else(|| shown_k2_card(c, a))
            }
            Some(a) => shown_k2_card(c, a),
            None => shown_choice(c),
        });
    }
    if let Some(s) = &doc.secret {
        return Some(shown_secret(s));
    }
    if let Some(h) = &doc.handoff {
        return Some(shown_handoff(h));
    }
    None
}

/// A permission card's shown hash: the stored requests on it, in order
/// (one for a single card, every item for a batch).
fn shown_permission_card(doc: &OverlayDoc) -> Option<String> {
    let reqs = crate::permission::store::for_card_any(&doc.id).ok()?;
    shown_permission_reqs(&reqs)
}

/// A permission card's shown hash from its requests (one, or a batch).
pub(crate) fn shown_permission_reqs(reqs: &[k2_core::permission::request::PermissionRequest]) -> Option<String> {
    match reqs.len() {
        0 => None,
        1 => Some(shown_permission(&reqs[0])),
        _ => Some(canon(json!({ "v": 1, "batch": reqs.iter().map(shown_permission).collect::<Vec<_>>() }))),
    }
}

/// The answer's echo of `shownSha256` (§9.3, §10.4): absent → not
/// confirmed (0); equal → confirmed (1); different → 409 `card_changed`
/// with the current hash and the current card, and nothing is decided.
pub(crate) fn check_echo(params: &HashMap<String, String>, current: &str, doc: Option<&OverlayDoc>) -> Result<i64, CliResponse> {
    let sent = params.get("shownSha256").or_else(|| params.get("shown_sha256")).map(|s| s.trim()).filter(|s| !s.is_empty());
    match sent {
        None => Ok(0),
        Some(s) if s.eq_ignore_ascii_case(current) => Ok(1),
        Some(_) => Err(CliResponse {
            status: "409 Conflict",
            content_type: "application/json",
            body: json!({
                "ok": false,
                "error": {
                    "code": "card_changed",
                    "hint": "the card changed since it was drawn: draw it again from this answer's card and let the person answer again",
                    "shownSha256": current,
                },
                "card": doc,
            })
            .to_string(),
        }),
    }
}

/// The 0-based index of `answer` among the options; None for a custom
/// answer (which is never hashed or stored).
pub(crate) fn answer_index(c: &ChoiceBody, answer: &str) -> (Option<i64>, Option<String>) {
    match c.options.iter().position(|o| o.label == answer) {
        Some(i) => (Some(i as i64), Some(store::sha256_hex(answer.as_bytes()))),
        None => (None, None),
    }
}

/// A permission (catalog) request's row: `kind permission`, `tier admin`,
/// the request's ids, values hash and shown hash, asked by its agent (or
/// by K2 for a card K2 presented itself: no session asked it).
pub(crate) fn permission_row(event: &str, r: &k2_core::permission::request::PermissionRequest, a: &Approver, params: Option<&HashMap<String, String>>) -> NewRow {
    let mut row = base(event, "admin", "permission", a, params);
    row.action = Some(r.action.clone());
    row.card_id = r.card_id.clone();
    row.request_id = Some(r.display_id().to_string());
    row.batch_id = r.batch_id.clone();
    row.conversation_id = r.conversation_id.clone();
    if r.session_id.is_some() {
        asked_by_agent(&mut row, &r.workspace_id);
        row.asked_by_session_id = r.session_id.clone();
    } else {
        asked_by_k2(&mut row);
        row.asked_by_workspace_id = None;
    }
    if let Some(t) = r.params.get("target").and_then(Value::as_str) {
        row.target_workspace_id = crate::permission::routes::workspace_id_of(t).or_else(|| Some(t.to_string()));
    }
    row.asked_for_kind = Some(if r.asked_for.is_some() { "login" } else { "anyone" }.into());
    row.asked_for_id = r.asked_for.as_deref().map(|l| k2_core::connect_users::user_uuid(l).ok().flatten().unwrap_or_else(|| l.to_string()));
    row.params_sha256 = Some(r.params_hash.clone());
    row.shown_sha256 = shown_permission(r);
    row.scope_kind = "workspace".into();
    row.scope_ref = Some(r.workspace_id.clone());
    row
}

/// The answer record's `outcome` for a decided request's state.
pub(crate) fn permission_outcome(state: k2_core::permission::request::RequestState) -> &'static str {
    use k2_core::permission::request::RequestState as S;
    match state {
        S::Approved => "applied",
        S::AlreadyDone => "already_done",
        S::Stale => "stale",
        S::Failed => "failed",
        _ => "none",
    }
}

/// A person changed a card-backed switch directly (`/cli/agent-access/set`
/// from Settings or the CLI, not a card): ON writes `set_directly` (grant
/// until revoked), OFF writes `revoked` against the newest grant row.
/// Toggles no card turns on write nothing.
pub(crate) fn switch_set_directly(caller: &crate::sidecar_routes::Caller, body: &[u8], params: &HashMap<String, String>) {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return };
    let toggle = v.get("toggle").and_then(Value::as_str).unwrap_or("");
    let actions = store::actions_for_toggle(toggle);
    let Some(action) = actions.first() else { return };
    let on = match v.get("value") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => return,
    };
    let Some(ws) = v.get("workspace").and_then(Value::as_str).and_then(crate::permission::routes::workspace_id_of) else { return };
    let approver = match caller {
        crate::sidecar_routes::Caller::Owner => Approver::owner_token(),
        // A direct switch's login: `password` only when its bound session
        // says how it signed in; else `unknown`.
        crate::sidecar_routes::Caller::Login { username } => {
            let mut a = Approver::login(username);
            if bound_session().filter(|s| &s.username == username).is_none() {
                a.auth_method = "unknown";
            }
            a
        }
        crate::sidecar_routes::Caller::Shell { project_id } => Approver {
            kind: "shell",
            id: format!("shell:{project_id}"),
            name: None,
            role: Some("owner".into()),
            auth_method: "owner_token",
            session_minted_by: None,
            observed_surface: None,
        },
        _ => return,
    };
    let event = if on { store::event::SET_DIRECTLY } else { store::event::REVOKED };
    let mut row = base(event, "admin", "permission", &approver, Some(params));
    row.action = Some(action.to_string());
    row.asked_by_kind = "person".into();
    row.asked_by_workspace_id = None;
    row.target_workspace_id = Some(ws.clone());
    row.card_origin = None;
    row.scope_kind = "workspace".into();
    row.scope_ref = Some(ws.clone());
    row.shown_sha256 = canon(json!({ "v": 1, "toggle": toggle, "value": on }));
    row.proof = "click".into();
    if row.surface_source == "claimed" && params.get("client").is_none() {
        row.surface = "web".into();
    }
    row.place = "none".into();
    if on {
        row.decision = "approved_standing".into();
        row.grant = "until_revoked".into();
        row.outcome = "applied".into();
    } else {
        row.decision = "revoked".into();
        row.outcome = "applied".into();
        row.revoke_via = Some(if row.surface == "cli" { "cli" } else { "settings" }.into());
        row.revokes_row_id = k2_core::db::try_shared().and_then(|db| store::latest_standing_grant(&db.lock(), &ws, actions));
    }
    write(&row);
}

/// A signed approval's row. Signatures stay admin-gated in this build
/// (`approve.request`), so `tier admin`. Ids and the
/// payload's hash only: never the payload or the signature record.
pub(crate) fn signature_row(event: &str, r: &k2_core::approve_requests::ApprovalRequest, a: &Approver) -> NewRow {
    let via: HashMap<String, String> = r.answered_via.iter().map(|v| ("client".to_string(), v.clone())).collect();
    let mut row = base(event, "admin", "signature", a, Some(&via));
    asked_by_agent(&mut row, &r.workspace_id);
    row.asked_by_session_id = r.session_id.clone();
    row.card_id = r.card_id.clone();
    row.request_id = Some(r.id.clone());
    row.conversation_id = r.conversation_id.clone();
    row.asked_for_kind = Some("login".into());
    row.asked_for_id = Some(r.person_id.clone());
    row.params_sha256 = Some(r.payload_sha256.clone());
    row.shown_sha256 = shown_signature(&r.payload_sha256);
    row.scope_kind = "thing".into();
    row.scope_ref = Some(r.id.clone());
    if row.surface == "phone" {
        row.place = "phone_approvals".into();
    }
    row
}

/// Write one row (never while holding the database lock).
pub(crate) fn write(row: &NewRow) -> Option<store::RowRef> {
    store::record(row)
}

#[cfg(test)]
#[path = "card_audit_tests.rs"]
mod tests;
