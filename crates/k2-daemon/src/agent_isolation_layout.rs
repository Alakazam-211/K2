//! Agent Isolation M2, B4: the owner's switch for root-owned agent scopes
//! (`design-agent-isolation-m2-b4-nftables` "What the B4 code does":
//! `agents setup` runs only on an owner action).
//!
//! `k2 agent isolation layout on|off|status`, over
//! `POST /cli/agent-isolation/layout {mode: "on"|"off"|"status", confirmToken?}`
//! and `GET /cli/agent-isolation/layout` (status):
//!
//! - **status** — the owner token, an Owner login or an Admin login:
//!   `agents layout` (the helper's report), whether scopes are being placed
//!   now, the owner's setting, and what `/boot-status` says (why off, the
//!   P1 answer, `kernel.pid_max`, sessions still in the old layout).
//! - **on** — the owner only, with this computer's owner check
//!   (`presence::ISOLATION_LAYOUT`: a token from `/cli/vault/confirm/finish`,
//!   or this computer's own prompt where it has one). Then `agents setup`,
//!   `agents layout` (must be ready, P1 refused), the setting, and scope
//!   placement from now on: new sessions, job runs and services each get a
//!   scope at their next start; running sessions keep their place. Setup
//!   also writes the bus policy and the daemon unit's `Delegate=no`
//!   drop-in: until a full stop and start of the unit (the daemon and
//!   k2-ptyd) its delegation reads `pending-full-restart`, and the answer
//!   names that command with the sessions it would end
//!   (`agent_isolation_delegation`). An
//!   Admin login can't give the owner check, so it can't turn this on. An
//!   agent asking gets the `agent.isolation-layout` card's line.
//! - **off** — the owner only (it loosens isolation; as with the folder
//!   fence, an Admin may only tighten). Refused while a fenced session runs
//!   in a scope (it depends on the fenced slice). Else no new session gets a
//!   scope from now on, the setting is off, and with no scope live the
//!   slices are removed (`agents teardown`); with unfenced scopes still live
//!   the slices stay and the next daemon start with none live removes them.
//!
//! Every change and refusal of on/off is audited (`agent.isolation_layout`).
//! The owner's setting lives in its own file
//! (`k2_core::agent_scope::owner_choice`): the generic settings route can't
//! write it.

use std::collections::HashMap;

use k2_core::agent_scope::{self, OwnerChoice};
use k2_core::brand::CLI_NAME;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::Caller;
use crate::vault_routes::presence;

pub const ROUTE: &str = "/cli/agent-isolation/layout";
pub const MAX_BODY: usize = 4 * 1024;

/// The audit event of every on/off.
const AUDIT_EVENT: &str = "agent.isolation_layout";

/// Who asks, at their current role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Who {
    /// The owner token (a terminal outside K2, the desktop app).
    Owner,
    /// An Owner-role Connect login.
    OwnerLogin(String),
    /// An Admin login.
    Admin(String),
    /// A session passport (agent or shell tab), an App pass or an API key.
    NotAPerson,
}

impl Who {
    fn audit_user(&self) -> String {
        match self {
            Who::Owner => "owner".into(),
            Who::OwnerLogin(u) => format!("owner:{u}"),
            Who::Admin(u) => format!("admin:{u}"),
            Who::NotAPerson => "passport".into(),
        }
    }
}

/// What the route needs from the root helper and the daemon's placement,
/// so the tests run on stubs (never a root call, never this box's placement).
pub(crate) trait Host {
    /// `Err(why)` unless the helper serves `agents scope` here (protocol 19,
    /// `namespaces.agentscope`).
    fn helper_ok(&self) -> Result<(), String>;
    /// One `agents <verb>` call (daemon class): its JSON answer.
    fn agents(&self, verb: &str) -> Result<Value, String>;
    /// New sessions get scopes from now on (`layout`: the ready report).
    fn start_placing(&self, layout: &Value);
    /// No new session gets a scope from now on.
    fn stop_placing(&self);
    /// Scopes are being placed now.
    fn placing(&self) -> bool;
    /// The agent sessions running now (a full restart of the daemon's unit
    /// would end them all).
    fn running_sessions(&self) -> usize;
    /// The agents table (stage 1, log-only) applied now: after `on`, whose
    /// `agents setup` may have re-made the slices. Never an error (`off`
    /// with the reason).
    fn nft_apply(&self) -> Value;
    /// The agents table's state now (`stale` when a slice or the daemon's
    /// unit was re-made since the load).
    fn nft_status(&self) -> Value;
    /// The agents table removed: it applies only while scopes are placed.
    fn nft_remove(&self) -> Value;
    /// Fenced sessions' terminal devices now (the device rule or the
    /// shared mode, and what's held).
    fn terminals(&self, layout: Option<&Value>) -> Value;
}

/// This daemon: the root helper and `k2_core::agent_scope`.
struct Live;

impl Host for Live {
    fn helper_ok(&self) -> Result<(), String> {
        let st = crate::root_helper::state();
        if crate::agent_isolation::agentscope_ok(&st) {
            Ok(())
        } else {
            Err(crate::agent_isolation::scope_helper_needed(&st))
        }
    }

    fn agents(&self, verb: &str) -> Result<Value, String> {
        let out = crate::root_helper::call(&["agents".to_string(), verb.to_string()], None)?;
        serde_json::from_slice(&out).map_err(|e| format!("agents {verb}: not JSON: {e}"))
    }

    fn start_placing(&self, layout: &Value) {
        // The running sessions' allowance first, then the placer: a session
        // in the old layout is never refused between the two.
        let mut st = agent_scope::box_state().unwrap_or_default();
        st.why_off = None;
        crate::agent_isolation::note_layout(&mut st, layout);
        st.old_layout = crate::agent_isolation::running_in_old_layout(layout);
        agent_scope::set_box_state(st);
        // 0.47.1 walls: the owner's scopes enforce (record mode, if it was
        // on, ends here), before the device mode and the kernel default read it.
        k2_core::agent_walls::set_mode(k2_core::agent_walls::Mode::Enforce, None);
        crate::agent_isolation::install_scope_caller();
        crate::agent_isolation::refresh_terminal_devices(&crate::root_helper::state());
        k2_core::log_debug!("[agents] the owner turned scopes on: the root helper places each new agent session, job run and service in its own scope");
        // The kernel checks' default (on where the server supports them and
        // an agent's folder fence is on), now that scopes are placed.
        crate::agent_isolation_kernel::default_on_change();
    }

    fn stop_placing(&self) {
        let was = agent_scope::clear_caller();
        k2_core::agent_walls::set_mode(k2_core::agent_walls::Mode::Off, Some(crate::agent_isolation::WHY_OFF_BY_OWNER.to_string()));
        crate::agent_isolation::refresh_terminal_devices(&crate::root_helper::state());
        let mut st = agent_scope::box_state().unwrap_or_default();
        st.why_off = Some(crate::agent_isolation::WHY_OFF_BY_OWNER.to_string());
        agent_scope::set_box_state(st);
        k2_core::log_debug!("[agents] the owner turned scopes off (were placing: {was}): new sessions get no scope");
    }

    fn placing(&self) -> bool {
        agent_scope::scope_placement()
    }

    fn running_sessions(&self) -> usize {
        crate::v2_session_map::snapshot().len()
    }

    fn nft_apply(&self) -> Value {
        crate::agent_isolation_nft::apply_now("the owner turned scopes on")
    }

    fn nft_status(&self) -> Value {
        crate::agent_isolation_nft::status_now()
    }

    fn nft_remove(&self) -> Value {
        crate::agent_isolation_nft::remove_now("the owner turned scopes off")
    }

    fn terminals(&self, layout: Option<&Value>) -> Value {
        crate::agent_isolation::terminals_status_now(layout)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    On,
    Off,
    Status,
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn answer(code: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(code), content_type: "application/json", body: v.to_string() }
}

fn refuse(code: u16, err: &str, hint: impl Into<String>) -> CliResponse {
    answer(code, json!({ "error": { "code": err, "hint": hint.into() } }))
}

/// The owner token, a login at its current role, or not a person.
fn who_of(caller: &Caller) -> Result<Who, CliResponse> {
    match caller {
        Caller::Owner => Ok(Who::Owner),
        Caller::Login { username } => match k2_core::connect_users::role_for_user(username) {
            Some(k2_core::connect_users::Role::Owner) => Ok(Who::OwnerLogin(username.clone())),
            Some(k2_core::connect_users::Role::Admin) => Ok(Who::Admin(username.clone())),
            _ => Err(refuse(403, "owner_only", "the agent scope layout is the server owner's (an admin may read its status)")),
        },
        Caller::Shell { .. } | Caller::Agent(_) | Caller::AdminAgent(_) | Caller::WrongCredential => Ok(Who::NotAPerson),
        Caller::Invalid => Err(refuse(401, "unauthorized", "the owner token or an owner or admin Connect login")),
    }
}

/// An agent's (or any passport's) refusal: the walls map adds the
/// `agent.isolation-layout` card's line to it for `on`.
fn not_a_person() -> CliResponse {
    refuse(
        403,
        "owner_only",
        format!(
            "the agent scope layout is the server's owner's to change, with this computer's owner check, from a terminal of their own ({CLI_NAME} agent isolation layout on|off). Agents: don't change logins or settings for it; ask your owner"
        ),
    )
}

/// The mode: a GET is status only (a GET naming `on` or `off` is 405); a
/// POST says it in its JSON body.
fn parse(is_post: bool, body: &[u8], params: &HashMap<String, String>) -> Result<(Mode, Option<String>), CliResponse> {
    let mode_of = |m: &str| match m {
        "on" => Some(Mode::On),
        "off" => Some(Mode::Off),
        "status" => Some(Mode::Status),
        _ => None,
    };
    if !is_post {
        return match params.get("mode").map(String::as_str) {
            None | Some("status") => Ok((Mode::Status, None)),
            Some("on" | "off") => Err(answer(405, json!({ "error": { "code": "method_not_allowed", "hint": "turning scopes on or off is a POST" } }))),
            Some(other) => Err(refuse(400, "bad_request", format!("mode is on, off or status (got {other:?})"))),
        };
    }
    let v: Value = serde_json::from_slice(body).map_err(|_| refuse(400, "bad_request", "the body is JSON: {\"mode\": \"on\" | \"off\" | \"status\"}"))?;
    let m = v.get("mode").and_then(Value::as_str).unwrap_or("");
    let mode = mode_of(m).ok_or_else(|| refuse(400, "bad_request", format!("mode is on, off or status (got {m:?})")))?;
    let token = v.get("confirmToken").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    Ok((mode, token))
}

/// The route (TCP; `serve_tcp`), on this daemon.
pub fn handle(caller: Caller, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    handle_with(&Live, caller, is_post, body, params, ingress)
}

pub(crate) fn handle_with(host: &dyn Host, caller: Caller, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    let who = match who_of(&caller) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (mode, token) = match parse(is_post, body, params) {
        Ok(x) => x,
        Err(r) => return r,
    };
    match mode {
        Mode::Status => status(host, &who),
        Mode::On => turn_on(host, &who, token.as_deref(), ingress),
        Mode::Off => turn_off(host, &who, ingress),
    }
}

/// The `agent.isolation-layout` card's Allow: the same entry as the person
/// who clicked, at their current role, with the confirm token the answer
/// carried (if any). The card's click is not this computer's owner check:
/// the route asks for it again (this computer's own prompt where it has one,
/// else the token), and refuses without it.
pub(crate) fn card_entry(who: &crate::permission::actions::Answerer, confirm: Option<&str>) -> CliResponse {
    let w = match who {
        crate::permission::actions::Answerer::OwnerToken => Who::Owner,
        crate::permission::actions::Answerer::AdminAgent(_) => return refuse(403, "owner_only", "only the server's owner turns on agent scopes"),
        crate::permission::actions::Answerer::Login { user, .. } => match k2_core::connect_users::role_for_user(user) {
            Some(k2_core::connect_users::Role::Owner) => Who::OwnerLogin(user.clone()),
            Some(k2_core::connect_users::Role::Admin) => Who::Admin(user.clone()),
            _ => return refuse(403, "owner_only", "only the server's owner turns on agent scopes"),
        },
    };
    turn_on(&Live, &w, confirm, "permission-card")
}

fn audit(who: &Who, outcome: impl Into<String>, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, &who.audit_user(), outcome, ingress, "-", "cli"));
}

/// The vault caller this computer's owner check is made for.
fn vault_caller(who: &Who) -> crate::vault::actor::VaultCaller {
    use crate::vault::actor::{Channel, VaultCaller};
    match who {
        Who::OwnerLogin(u) => VaultCaller { actor: k2_vault::Actor::Login { username: u.clone(), role: k2_vault::Role::Owner }, channel: Channel::Login, session_id: None },
        _ => VaultCaller { actor: k2_vault::Actor::Owner, channel: Channel::Plain, session_id: None },
    }
}

/// This computer's owner check for turning scopes on (mirrors
/// `connect_users_routes::owner_login_gate`): refused with the confirm the
/// CLI gets (`confirm.action`, `confirm.secretId`).
fn owner_check(who: &Who, token: Option<&str>, ingress: &str) -> Result<(), CliResponse> {
    presence::isolation_layout_change(&vault_caller(who), token, ingress).map_err(|e| {
        answer(
            e.status,
            json!({
                "error": { "code": e.code, "hint": e.hint },
                "confirm": { "action": presence::ISOLATION_LAYOUT, "secretId": presence::ISOLATION_LAYOUT_BINDING },
            }),
        )
    })
}

fn by_of(who: &Who) -> String {
    who.audit_user()
}

fn turn_on(host: &dyn Host, who: &Who, token: Option<&str>, ingress: &str) -> CliResponse {
    match who {
        Who::Owner | Who::OwnerLogin(_) => {}
        Who::Admin(_) => {
            audit(who, "refused on: admin", ingress);
            return refuse(
                403,
                "owner_only",
                format!(
                    "only the server's owner turns on a root-owned scope for every agent session: it takes this computer's owner check, which an admin login can't give. Ask the owner to run {CLI_NAME} agent isolation layout on (an admin may read {CLI_NAME} agent isolation layout status)"
                ),
            );
        }
        Who::NotAPerson => {
            audit(who, "refused on: not a person", ingress);
            return not_a_person();
        }
    }
    if host.placing() && agent_scope::owner_choice() == OwnerChoice::On {
        return answer(200, json!({ "ok": true, "changed": false, "placing": true, "setting": "on", "message": "already on: every new agent session gets its own root-owned scope" }));
    }
    // Before this computer's prompt: a box that can't place scopes says so
    // without asking the owner for anything.
    if let Err(why) = host.helper_ok() {
        audit(who, format!("refused on: {why}"), ingress);
        return refuse(409, "helper_needed", why);
    }
    if let Err(r) = owner_check(who, token, ingress) {
        audit(who, "refused on: no owner check", ingress);
        return r;
    }
    let setup = match host.agents("setup") {
        Ok(v) => v,
        Err(e) => {
            audit(who, format!("refused on: agents setup: {e}"), ingress);
            return refuse(409, "setup_failed", format!("agents setup: {e}. Nothing was turned on"));
        }
    };
    let layout = match host.agents("layout") {
        Ok(v) => v,
        Err(e) => {
            audit(who, format!("refused on: agents layout: {e}"), ingress);
            return refuse(409, "layout_unreadable", format!("agents setup ran, but agents layout failed: {e}. Nothing places scopes; run {CLI_NAME} agent isolation layout status"));
        }
    };
    if let Err(why) = crate::agent_isolation::layout_ready(&layout) {
        audit(who, format!("refused on: layout not ready: {why}"), ingress);
        return answer(
            409,
            json!({
                "error": {
                    "code": "layout_not_ready",
                    "hint": format!("{why}. The slices agents setup made stay in place, and nothing places scopes; {CLI_NAME} agent isolation layout status shows the report"),
                },
                "setup": setup,
                "layout": layout,
            }),
        );
    }
    if let Err(e) = agent_scope::set_owner_choice(true, &by_of(who)) {
        audit(who, format!("refused on: the setting: {e}"), ingress);
        return refuse(500, "store_unavailable", format!("the layout is ready, but the setting could not be kept: {e}. Nothing places scopes"));
    }
    host.start_placing(&layout);
    // The agents table after the placer: it applies only while scopes are
    // placed, and names the slices `agents setup` just made.
    let nft = host.nft_apply();
    let old = crate::agent_isolation::running_in_old_layout(&layout).len();
    audit(who, format!("ok on (agents running in the old layout: {old})"), ingress);
    answer(
        200,
        json!({
            "ok": true,
            "changed": true,
            "placing": true,
            "setting": "on",
            "appliesTo": "new sessions, job runs and services: each gets its own root-owned scope at its next start. Running sessions keep their place until they restart",
            "agentsInOldLayout": old,
            "busPolicy": crate::agent_isolation_delegation::bus_policy(&layout),
            "delegation": crate::agent_isolation_delegation::delegation(&layout),
            "fullRestart": crate::agent_isolation_delegation::full_restart(&layout, host.running_sessions()),
            "nft": nft,
            "setup": setup,
            "layout": layout,
        }),
    )
}

/// One live scope from `agents layout`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveScope {
    ws: String,
    id: String,
    fenced: bool,
}

fn live_scopes(layout: &Value) -> Vec<LiveScope> {
    layout["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some(LiveScope { ws: s["ws"].as_str()?.to_string(), id: s["id"].as_str()?.to_string(), fenced: s["kind"].as_str() == Some("fenced") })
        })
        .collect()
}

/// The agent's name for a workspace id, else the id.
fn handle_of(ws: &str) -> String {
    k2_core::workspace_session_handles::workspace_address_name_shared(ws).unwrap_or_else(|_| ws.to_string())
}

fn turn_off(host: &dyn Host, who: &Who, ingress: &str) -> CliResponse {
    match who {
        Who::Owner | Who::OwnerLogin(_) => {}
        Who::Admin(_) => {
            audit(who, "refused off: admin", ingress);
            return refuse(
                403,
                "owner_only",
                format!(
                    "only the server's owner turns agent scopes off: it loosens agent isolation (as with an agent's folder fence, an admin may only tighten). An admin may read {CLI_NAME} agent isolation layout status"
                ),
            );
        }
        Who::NotAPerson => {
            audit(who, "refused off: not a person", ingress);
            return not_a_person();
        }
    }
    let layout = match host.helper_ok() {
        Ok(()) => match host.agents("layout") {
            Ok(v) => Some(v),
            Err(e) => {
                audit(who, format!("refused off: agents layout: {e}"), ingress);
                return refuse(409, "layout_unreadable", format!("agents layout: {e}. Nothing was changed: the live scopes can't be listed"));
            }
        },
        Err(why) if host.placing() => {
            audit(who, format!("refused off: {why}"), ingress);
            return refuse(409, "helper_needed", format!("{why}. Nothing was changed: scopes are being placed, and the live ones can't be listed without the helper"));
        }
        Err(_) => None,
    };
    let scopes = layout.as_ref().map(live_scopes).unwrap_or_default();
    let fenced: Vec<Value> = scopes
        .iter()
        .filter(|s| s.fenced)
        .map(|s| json!({ "agent": handle_of(&s.ws), "workspaceId": s.ws, "scope": format!("k2-agent-{}:{}.scope", s.ws, s.id) }))
        .collect();
    if !fenced.is_empty() {
        audit(who, format!("refused off: {} fenced scope(s) live", fenced.len()), ingress);
        let names: Vec<String> = fenced.iter().map(|f| format!("{} ({})", f["agent"].as_str().unwrap_or(""), f["scope"].as_str().unwrap_or(""))).collect();
        return answer(
            409,
            json!({
                "error": {
                    "code": "fenced_scopes_live",
                    "hint": format!(
                        "{} fenced agent session(s) run in a scope, and a fenced session depends on the fenced slice: {}. End them first (restart or stop those agents), then run {CLI_NAME} agent isolation layout off again. Nothing was changed",
                        fenced.len(),
                        names.join(", ")
                    ),
                    "fenced": fenced,
                },
            }),
        );
    }
    if let Err(e) = agent_scope::set_owner_choice(false, &by_of(who)) {
        audit(who, format!("refused off: the setting: {e}"), ingress);
        return refuse(500, "store_unavailable", format!("the setting could not be kept: {e}. Nothing was changed"));
    }
    let was_placing = host.placing();
    host.stop_placing();
    // The agents table goes with the placement (it names the slices and
    // applies only while scopes are placed).
    let nft = host.nft_remove();
    let mut out = json!({
        "ok": true,
        "changed": true,
        "placing": false,
        "setting": "off",
        "wasPlacing": was_placing,
        "appliesTo": format!("new sessions, job runs and services start without a scope from now on (the layout from before; the next daemon start says which in {} app doctor)", k2_core::brand::CLI_NAME),
        "liveScopes": scopes.len(),
        "nft": nft,
    });
    match &layout {
        Some(l) if crate::agent_isolation::teardown_due(l) => match host.agents("teardown") {
            Ok(v) => {
                out["teardown"] = v;
                out["message"] = json!("no scope was live: the agent slices were removed (agents teardown)");
            }
            Err(e) => {
                out["teardownError"] = json!(e);
                out["message"] = json!("no scope was live, but agents teardown failed; the next daemon start tries again");
            }
        },
        Some(_) if !scopes.is_empty() => {
            out["message"] = json!(format!(
                "{} unfenced session(s) keep their scopes until they end. The agent slices stay until the next daemon start with none live, which removes them",
                scopes.len()
            ));
        }
        _ => {
            out["message"] = json!("the agent slices aren't set up: nothing to remove");
        }
    }
    let outcome = format!("ok off (scopes live: {}, teardown: {})", scopes.len(), out.get("teardown").map_or("no", |_| "yes"));
    audit(who, outcome, ingress);
    answer(200, out)
}

fn status(host: &dyn Host, who: &Who) -> CliResponse {
    if *who == Who::NotAPerson {
        return refuse(403, "owner_only", "the agent scope layout's status is for the server's owner or an admin");
    }
    let (layout, layout_error) = match host.helper_ok().and_then(|()| host.agents("layout")) {
        Ok(v) => (Some(v), None),
        Err(e) => (None, Some(e)),
    };
    let placing = host.placing();
    let delegation = layout.as_ref().map(|l| {
        (
            crate::agent_isolation_delegation::bus_policy(l).map(str::to_string),
            crate::agent_isolation_delegation::delegation(l).map(str::to_string),
            crate::agent_isolation_delegation::full_restart(l, host.running_sessions()),
        )
    });
    let (bus_policy, delegation, full_restart) = delegation.unwrap_or_default();
    let mut sockblock = k2_core::agent_sockblock::status_json();
    let agents_dir = k2_core::paths::k2_home().join("agents");
    sockblock["refused"] = json!(k2_core::agent_sockblock::refused_from_logs(&agents_dir));
    sockblock["allow"] = json!(allow_lists(&agents_dir));
    let fenced = crate::agent_isolation::any_fenced();
    let identity = k2_core::agent_cgroup::availability().is_ok() && !k2_core::agent_cgroup::switch_off();
    // 0.47.1 walls, record mode: the bus policy comes with the owner's
    // `layout on`, so its absence is what record mode is, said as a note.
    let recording = k2_core::agent_walls::recording();
    let w = Facts {
        linux: cfg!(target_os = "linux"),
        bus_policy: if recording { None } else { bus_policy.as_deref() },
        fenced,
        identity,
        sockblock: &sockblock,
        daemon_nnp: crate::vault::human::daemon_no_new_privs_warning(),
        ssh_agents: allowed_ssh_agents(&sockblock["allow"]),
    };
    let mut warnings = layout_warnings(&w);
    if recording {
        warnings.push(line("note", crate::agent_walls_record::RECORD_NOTE));
    }
    warnings.extend(home_overlap_warnings());
    let choice = agent_scope::owner_choice();
    let b = agent_scope::box_state().unwrap_or_default();
    let why_off = if placing {
        None
    } else {
        b.why_off.clone().or_else(|| {
            Some(match choice {
                OwnerChoice::NotSet => crate::agent_isolation::why_off_not_turned_on(),
                OwnerChoice::Off => crate::agent_isolation::WHY_OFF_BY_OWNER.to_string(),
                OwnerChoice::On => format!("turned on, but not placing scopes on this daemon ({CLI_NAME} app doctor says why)"),
            })
        })
    };
    answer(
        200,
        json!({
            "ok": true,
            "placing": placing,
            "setting": choice.as_str(),
            "whyOff": why_off,
            "p1": b.p1,
            "pidMax": b.pid_max,
            "oldLayout": b.old_layout.iter().map(|(ws, why)| json!({ "agent": ws, "why": why })).collect::<Vec<_>>(),
            "busPolicy": bus_policy,
            "delegation": delegation,
            "fullRestart": full_restart,
            // The A2 ruling: which kind of box, and what isn't held.
            "boxKind": crate::agent_isolation_delegation::box_kind(layout.as_ref()),
            "openAgents": crate::agent_isolation_delegation::open_agents(layout.as_ref()),
            // The Unix-socket block: its mode, and whether this box runs it
            // (below 5.19 or Yama scope 2-3 it doesn't; review rulings 2, 7),
            // the sockets the agents' logs say it refused, and each agent's
            // allow list.
            "sockblock": sockblock,
            // What the owner should fix, worst first (`red`, `yellow`), and
            // what only holds in part (`note`).
            "warnings": warnings,
            // The agents table (stage 1, log-only): logging, stale, missing
            // or off, and why.
            "nft": host.nft_status(),
            // Fenced sessions' terminal devices: the device rule on their
            // scopes (protocol 22, with scopes placed) or the shared mode.
            "terminals": host.terminals(layout.as_ref()),
            // The kernel checks: computed from the state.
            "kernelChecks": crate::agent_isolation_kernel::row_now(layout.as_ref()),
            // 0.47.1 walls: off, record or enforce, and what record mode
            // counted (what the walls would refuse).
            "walls": crate::agent_walls_record::status_json(),
            // W-B3: owner-token use from agent sessions (recorded, never refused).
            "ownerTokenRecord": crate::agent_walls_owner_token::status_json(),
            "layout": layout,
            "layoutError": layout_error,
        }),
    )
}

/// Each agent's allow list (`~/.k2/agents/<ws>/sockets.allow`): the
/// sockets the block takes, and the entries it never takes with why.
fn allow_lists(agents_dir: &std::path::Path) -> Vec<Value> {
    #[cfg(unix)]
    // SAFETY: geteuid has no failure mode.
    let uid = unsafe { libc::geteuid() };
    #[cfg(not(unix))]
    let uid = 0;
    let home = k2_core::paths::k2_home();
    let Ok(rd) = std::fs::read_dir(agents_dir) else { return Vec::new() };
    let mut dirs: Vec<_> = rd.flatten().filter(|e| e.path().join(k2_core::agent_sockblock::ALLOW_NAME).is_file()).collect();
    dirs.sort_by_key(|e| e.file_name());
    dirs.iter()
        .map(|e| {
            let (ok, never) = k2_core::agent_sockblock::allow_list(&e.path(), &home, uid);
            json!({
                "workspace": e.file_name().to_string_lossy(),
                "allowed": ok,
                "neverAllowed": never.iter().map(|(p, why)| json!({ "path": p, "why": why })).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// The command that installs the bus policy (`agents setup`, through the
/// root helper, as `layout on` runs it).
pub const BUS_POLICY_FIX: &str = "agent isolation layout on";

/// What the status's warnings are made from.
pub struct Facts<'a> {
    pub linux: bool,
    /// `agents layout`'s `busPolicy`.
    pub bus_policy: Option<&'a str>,
    /// Some workspace has its folder fence on.
    pub fenced: bool,
    /// Agent identity is on (each agent's cgroup or scope).
    pub identity: bool,
    /// The Unix-socket block's status (`blocking`, `state`, `warning`).
    pub sockblock: &'a Value,
    /// The daemon runs with no-new-privileges: `(red, text)`.
    pub daemon_nnp: Option<(bool, String)>,
    /// `(workspace, path)` of each allowed socket that looks like an ssh-agent.
    pub ssh_agents: Vec<(String, String)>,
}

fn line(level: &str, text: impl Into<String>) -> Value {
    json!({ "level": level, "tag": level.to_ascii_uppercase(), "text": text.into() })
}

/// The status's warnings, worst first:
/// - RED: the bus policy missing while the fence or agent identity is on
///   (with the one command that installs it); fenced agents where the
///   Unix-socket block isn't refusing (the vault socket then can't keep a
///   fenced agent out); the daemon with no-new-privileges and no agent
///   identity;
/// - YELLOW: the bus policy in another state, the block's own warning, the
///   daemon with no-new-privileges (identity on), an allowed ssh-agent;
/// - NOTE: on Linux, a user systemd manager is held only by the block.
pub fn layout_warnings(f: &Facts) -> Vec<Value> {
    let mut out = Vec::new();
    let path = k2_root_proto::agent_scope_policy::BUS_POLICY_PATH;
    let on = f.fenced || f.identity;
    let blocking = f.sockblock["blocking"].as_bool() == Some(true);
    match f.bus_policy {
        Some("missing") if on => {
            let mut l = line("red", format!("the bus policy {path} is missing while the folder fence or agent identity is on: agents' processes can be moved by systemd for this user"));
            l["fix"] = json!(format!("{CLI_NAME} {BUS_POLICY_FIX}"));
            out.push(l);
        }
        Some(p) if p != "active" && p != "missing" && on => {
            let mut l = line("yellow", format!("the bus policy {path} is {p}"));
            l["fix"] = json!(format!("{CLI_NAME} {BUS_POLICY_FIX}"));
            out.push(l);
        }
        _ => {}
    }
    if f.linux && f.fenced && !blocking {
        let state = f.sockblock["state"].as_str().unwrap_or("not running");
        out.push(line(
            "red",
            format!(
                "agents have the folder fence on, but the Unix-socket block isn't refusing here ({state}): a fenced agent can reach your user's systemd and start a program outside {} that the vault socket takes for you",
                k2_core::brand::PRODUCT_NAME
            ),
        ));
    } else if let Some(w) = f.sockblock["warning"].as_str() {
        out.push(line("yellow", w));
    }
    if let Some((red, w)) = &f.daemon_nnp {
        out.push(line(if *red { "red" } else { "yellow" }, w.clone()));
    }
    for (ws, p) in &f.ssh_agents {
        out.push(line("yellow", format!("agent {ws}: {} ({p})", k2_core::agent_sockblock::SSH_AGENT_WARNING)));
    }
    if f.linux && on && blocking {
        out.push(line("note", "a user systemd manager this user can reach (/run/user/<uid>/bus, systemd-run --user) is held only by the Unix-socket block in enforce"));
    }
    out.sort_by_key(|l| match l["level"].as_str() {
        Some("red") => 0,
        Some("yellow") => 1,
        _ => 2,
    });
    out
}

/// `(workspace, path)` of each allowed socket in the status's allow lists
/// that looks like an ssh-agent.
pub fn allowed_ssh_agents(allow: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for a in allow.as_array().into_iter().flatten() {
        let ws = a["workspace"].as_str().unwrap_or("?").to_string();
        for p in a["allowed"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if k2_core::agent_sockblock::looks_like_ssh_agent(p) {
                out.push((ws.clone(), p.to_string()));
            }
        }
    }
    out
}

/// This box: `/proc/self/mountinfo` against the user's home folder and
/// K2's own (Linux).
fn home_overlap_warnings() -> Vec<Value> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    let (Ok(info), Some(home)) = (std::fs::read_to_string("/proc/self/mountinfo"), k2_core::paths::home_dir()) else { return Vec::new() };
    let home = std::fs::canonicalize(&home).unwrap_or(home);
    let k2 = k2_core::paths::k2_home();
    let k2 = std::fs::canonicalize(&k2).unwrap_or(k2);
    mounts_holding(&info, &[&home.to_string_lossy(), &k2.to_string_lossy()])
        .into_iter()
        .map(|p| {
            json!({
                "level": "warn",
                "tag": "WARN",
                "text": format!("This system mounts {p} from a folder that holds the home folder; the folder fence may not fully separate them here."),
            })
        })
        .collect()
}

/// One `/proc/<pid>/mountinfo` line: (device, root within it, mount point).
fn mount_line(l: &str) -> Option<(String, String, String)> {
    let f: Vec<&str> = l.split(' ').collect();
    let dev = f.get(2)?.to_string();
    Some((dev, unescape_mount(f.get(3)?), unescape_mount(f.get(4)?)))
}

/// mountinfo's octal escapes (`\040` for a space).
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && (b'0'..=b'3').contains(&b[i + 1]) && b[i + 2..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `p` is `dir` or below it (by path parts).
fn under(p: &str, dir: &str) -> bool {
    let d = dir.trim_end_matches('/');
    d.is_empty() || p == d || p.starts_with(&format!("{d}/"))
}

/// Every mount point that shows a folder holding one of `targets` (the
/// home folder, K2's home) somewhere other than its own path: the same
/// device, and the target's place on it at or below the mount's root. A
/// mount whose point is the target itself or a folder above it is the
/// target's own and is left out. Pure, over the text of a mountinfo.
pub fn mounts_holding(mountinfo: &str, targets: &[&str]) -> Vec<String> {
    let mounts: Vec<(String, String, String)> = mountinfo.lines().filter_map(mount_line).collect();
    let mut out: Vec<String> = Vec::new();
    for t in targets {
        // The mount the target is on (the longest mount point holding it;
        // the last one listed wins a tie, as the kernel stacks them).
        let Some((dev, root, mp)) = mounts
            .iter()
            .enumerate()
            .filter(|(_, m)| under(t, &m.2))
            .max_by_key(|(i, m)| (m.2.trim_end_matches('/').len(), *i))
            .map(|(_, m)| m.clone())
        else {
            continue;
        };
        let rest = t[mp.trim_end_matches('/').len()..].trim_start_matches('/');
        let in_fs = format!("{}/{rest}", root.trim_end_matches('/'));
        for (d, r, point) in &mounts {
            if d == &dev && under(&in_fs, r) && !under(t, point) && !out.iter().any(|o| o == point) {
                out.push(point.clone());
            }
        }
    }
    out
}

/// The TCP door's arm for [`ROUTE`] (`routes/dispatcher.rs`). `true`: the
/// dispatcher ends the connection (an over-cap body).
pub(crate) async fn serve_tcp(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    use tokio::io::AsyncReadExt;
    let body = if is_post {
        match crate::routes::http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
            Ok(b) => b,
            Err(refused) => {
                let r = refuse(413, "body_too_large", "request bodies here are at most 4 KiB");
                crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
                return true;
            }
        }
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    let caller = crate::sidecar_routes::caller_from_tcp(ROUTE, query, bearer, owner_token);
    let params = crate::routes::http::parse_params(path, query);
    let r = tokio::task::spawn_blocking(move || handle(caller, is_post, &body, &params, "cli"))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
    false
}

#[cfg(test)]
#[path = "agent_isolation_layout_tests.rs"]
mod tests;
